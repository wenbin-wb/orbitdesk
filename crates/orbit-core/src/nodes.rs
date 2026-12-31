use std::sync::Arc;

use orbit_domain::{
    ConnectionChange, Machine, MachineId, MachineInput, MachineStatusReport, OrbitError,
    PublicMachine, WorkspaceLock, WorkspaceSettings,
};

use crate::ports::{NodeRepository, WorkspaceStore};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeUpdate {
    pub machine: PublicMachine,
    pub connection_change: ConnectionChange,
}

#[derive(Clone)]
pub struct NodeService {
    nodes: Arc<dyn NodeRepository>,
    workspace: Arc<dyn WorkspaceStore>,
}

impl NodeService {
    pub fn new(nodes: Arc<dyn NodeRepository>, workspace: Arc<dyn WorkspaceStore>) -> Self {
        Self { nodes, workspace }
    }

    pub async fn lock_state(&self) -> Result<WorkspaceLock, OrbitError> {
        self.workspace.lock_state().await
    }

    pub async fn list(&self) -> Result<Vec<PublicMachine>, OrbitError> {
        self.require_open().await?;
        let mut machines = self.nodes.list().await?;
        machines.sort_by(|left, right| {
            right
                .is_top
                .cmp(&left.is_top)
                .then_with(|| left.position.cmp(&right.position))
        });
        Ok(machines
            .iter()
            .map(Machine::public_view)
            .collect::<Vec<_>>())
    }

    pub async fn get(&self, id: &MachineId) -> Result<PublicMachine, OrbitError> {
        self.require_open().await?;
        self.get_machine(id)
            .await
            .map(|machine| machine.public_view())
    }

    pub async fn create(&self, input: MachineInput, now: i64) -> Result<PublicMachine, OrbitError> {
        self.create_with_id(MachineId::generate(), input, now).await
    }

    pub async fn create_with_id(
        &self,
        id: MachineId,
        input: MachineInput,
        now: i64,
    ) -> Result<PublicMachine, OrbitError> {
        self.require_open().await?;
        let position = match input.position {
            Some(position) => position,
            None => i64::try_from(self.nodes.list().await?.len())
                .map_err(|_| OrbitError::internal("节点数量超出范围"))?,
        };
        let input = MachineInput {
            position: Some(position),
            ..input
        };
        let machine = Machine::create(id, input, now)?;
        self.nodes.insert(machine.clone()).await?;
        Ok(machine.public_view())
    }

    pub async fn update(
        &self,
        id: &MachineId,
        input: MachineInput,
        now: i64,
    ) -> Result<NodeUpdate, OrbitError> {
        self.require_open().await?;
        let mut machine = self.get_machine(id).await?;
        let connection_change = machine.apply_input(input, now)?;
        if !self.nodes.update(machine.clone()).await? {
            return Err(OrbitError::not_found("节点", id.as_str()));
        }
        Ok(NodeUpdate {
            machine: machine.public_view(),
            connection_change,
        })
    }

    pub async fn delete(&self, ids: &[MachineId]) -> Result<usize, OrbitError> {
        self.require_open().await?;
        let mut deleted = 0;
        for id in ids {
            if self.nodes.delete(id).await? {
                deleted += 1;
            }
        }
        Ok(deleted)
    }

    pub async fn record_status(
        &self,
        id: &MachineId,
        report: MachineStatusReport,
        now: i64,
    ) -> Result<PublicMachine, OrbitError> {
        self.require_open().await?;
        let mut machine = self.get_machine(id).await?;
        machine.apply_status_report(report, now);
        if !self.nodes.update(machine.clone()).await? {
            return Err(OrbitError::not_found("节点", id.as_str()));
        }
        Ok(machine.public_view())
    }

    pub async fn settings(&self) -> Result<WorkspaceSettings, OrbitError> {
        self.require_open().await?;
        self.workspace.settings().await
    }

    pub async fn save_settings(
        &self,
        settings: WorkspaceSettings,
    ) -> Result<WorkspaceSettings, OrbitError> {
        self.require_open().await?;
        self.workspace.save_settings(settings.clone()).await?;
        Ok(settings)
    }

    async fn get_machine(&self, id: &MachineId) -> Result<Machine, OrbitError> {
        self.nodes
            .get(id)
            .await?
            .ok_or_else(|| OrbitError::not_found("节点", id.as_str()))
    }

    async fn require_open(&self) -> Result<(), OrbitError> {
        if self.workspace.lock_state().await?.is_locked() {
            return Err(OrbitError::workspace_locked());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use orbit_domain::{
        ErrorCode, MachineStatus, MachineStatusReport, SecretString, WorkspaceLock,
        WorkspaceSettings,
    };

    use super::*;
    use crate::{MemoryWorkspaceStore, NodeRepository};

    fn service(
        lock: WorkspaceLock,
        settings: WorkspaceSettings,
    ) -> (Arc<MemoryWorkspaceStore>, NodeService) {
        let store = Arc::new(MemoryWorkspaceStore::new(lock, settings));
        let nodes: Arc<dyn NodeRepository> = store.clone();
        let workspace: Arc<dyn WorkspaceStore> = store.clone();
        (store, NodeService::new(nodes, workspace))
    }

    fn input(host: &str, password: &str) -> MachineInput {
        MachineInput {
            name: Some("Production".to_owned()),
            host: Some(host.to_owned()),
            port: Some(22),
            user: Some("ops".to_owned()),
            auth_method: Some("password".to_owned()),
            auth_value: Some(SecretString::from(password)),
            ..MachineInput::default()
        }
    }

    fn id(value: &str) -> MachineId {
        MachineId::parse(value).expect("valid id")
    }

    #[tokio::test]
    async fn service_crud_sorts_nodes_and_redacts_credentials() {
        let (_store, service) = service(WorkspaceLock::Open, WorkspaceSettings::default());

        let top = service
            .create_with_id(
                id("top"),
                MachineInput {
                    is_top: Some(true),
                    position: Some(9),
                    ..input("192.0.2.20", "top-secret")
                },
                100,
            )
            .await
            .expect("top node");
        assert_eq!(top.id.as_str(), "top");
        assert_eq!(top.position, 9);
        assert!(!format!("{top:?}").contains("top-secret"));

        service
            .create_with_id(id("z"), input("192.0.2.30", "zeroth"), 101)
            .await
            .expect("z node");
        service
            .create_with_id(id("a"), input("192.0.2.10", "first"), 102)
            .await
            .expect("a node");

        let listed = service.list().await.expect("list");
        let ordered = listed
            .iter()
            .map(|machine| machine.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ordered, vec!["top", "z", "a"]);

        let updated = service
            .update(
                &id("a"),
                MachineInput {
                    name: Some("Renamed".to_owned()),
                    ..MachineInput::default()
                },
                200,
            )
            .await
            .expect("update");
        assert_eq!(updated.machine.name, "Renamed");
        assert!(!updated.connection_change.changed);

        assert_eq!(
            service
                .delete(&[id("a"), id("missing")])
                .await
                .expect("delete"),
            1
        );
        assert_eq!(
            service.get(&id("a")).await.expect_err("deleted").code,
            ErrorCode::NotFound
        );
        assert!(service.get(&id("top")).await.is_ok());
    }

    #[tokio::test]
    async fn connection_changes_drive_status_and_host_trust_invalidation() {
        let (_store, service) = service(WorkspaceLock::Open, WorkspaceSettings::default());
        service
            .create_with_id(id("prod"), input("192.0.2.10", "secret"), 100)
            .await
            .expect("create");
        let online = service
            .record_status(
                &id("prod"),
                MachineStatusReport {
                    status: MachineStatus::Online,
                    checked_at: Some(150),
                    latency_ms: Some(18),
                    refresh_error: None,
                },
                150,
            )
            .await
            .expect("online");
        assert_eq!(online.status, MachineStatus::Online);
        assert!(online.online);

        let metadata = service
            .update(
                &id("prod"),
                MachineInput {
                    remark: Some("only metadata".to_owned()),
                    ..MachineInput::default()
                },
                200,
            )
            .await
            .expect("metadata update");
        assert!(!metadata.connection_change.changed);
        assert_eq!(metadata.machine.status, MachineStatus::Online);

        let target = service
            .update(
                &id("prod"),
                MachineInput {
                    host: Some("192.0.2.99".to_owned()),
                    ..MachineInput::default()
                },
                300,
            )
            .await
            .expect("target update");
        assert!(target.connection_change.changed);
        assert!(target.connection_change.target_changed);
        assert_eq!(target.machine.status, MachineStatus::Unchecked);
        assert!(!target.machine.online);
        assert!(target.machine.host_key.fingerprint.is_empty());
    }

    #[tokio::test]
    async fn workspace_lock_gates_every_machine_and_settings_operation() {
        let (store, service) = service(WorkspaceLock::Open, WorkspaceSettings::default());
        service
            .create_with_id(id("prod"), input("192.0.2.10", "secret"), 100)
            .await
            .expect("create while open");
        store.set_lock(WorkspaceLock::Locked).expect("lock");

        let errors = [
            service.list().await.expect_err("list"),
            service.get(&id("prod")).await.expect_err("get"),
            service
                .create_with_id(id("new"), input("192.0.2.20", "secret"), 101)
                .await
                .expect_err("create"),
            service
                .update(&id("prod"), MachineInput::default(), 102)
                .await
                .expect_err("update"),
            service.delete(&[id("prod")]).await.expect_err("delete"),
            service
                .record_status(
                    &id("prod"),
                    MachineStatusReport {
                        status: MachineStatus::Online,
                        checked_at: None,
                        latency_ms: None,
                        refresh_error: None,
                    },
                    103,
                )
                .await
                .expect_err("status"),
            service.settings().await.expect_err("settings"),
            service
                .save_settings(WorkspaceSettings::default())
                .await
                .expect_err("save settings"),
        ];
        assert!(
            errors
                .iter()
                .all(|error| error.code == ErrorCode::WorkspaceLocked)
        );
        assert_eq!(
            service.lock_state().await.expect("lock state"),
            WorkspaceLock::Locked
        );
    }

    #[tokio::test]
    async fn settings_round_trip_preserves_extra_fields_and_duplicate_ids_conflict() {
        let (_store, service) = service(WorkspaceLock::Open, WorkspaceSettings::default());
        let mut settings = WorkspaceSettings {
            auto_refresh: false,
            auto_refresh_configured: true,
            extra: BTreeMap::new(),
        };
        settings
            .extra
            .insert("theme".to_owned(), serde_json::json!("ocean"));
        let saved = service
            .save_settings(settings)
            .await
            .expect("save settings");
        assert_eq!(saved.extra["theme"], "ocean");
        let loaded = service.settings().await.expect("load settings");
        assert!(!loaded.auto_refresh_enabled());
        assert_eq!(loaded.extra["theme"], "ocean");

        service
            .create_with_id(id("dup"), input("192.0.2.10", "secret"), 100)
            .await
            .expect("first create");
        let duplicate = service
            .create_with_id(id("dup"), input("192.0.2.11", "secret"), 101)
            .await
            .expect_err("duplicate");
        assert_eq!(duplicate.code, ErrorCode::Conflict);
        assert_eq!(
            service
                .update(&id("missing"), MachineInput::default(), 102)
                .await
                .expect_err("missing update")
                .code,
            ErrorCode::NotFound
        );
    }
}
