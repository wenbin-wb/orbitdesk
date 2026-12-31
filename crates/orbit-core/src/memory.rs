use std::sync::{Mutex, MutexGuard};

use async_trait::async_trait;
use orbit_domain::{Machine, MachineId, OrbitError, WorkspaceLock, WorkspaceSettings};

use crate::ports::{NodeRepository, WorkspaceStore};

#[derive(Debug, Clone)]
struct MemoryState {
    machines: Vec<Machine>,
    settings: WorkspaceSettings,
    lock: WorkspaceLock,
}

pub struct MemoryWorkspaceStore {
    state: Mutex<MemoryState>,
}

impl Default for MemoryWorkspaceStore {
    fn default() -> Self {
        Self::new(WorkspaceLock::Open, WorkspaceSettings::default())
    }
}

impl MemoryWorkspaceStore {
    pub fn new(lock: WorkspaceLock, settings: WorkspaceSettings) -> Self {
        Self {
            state: Mutex::new(MemoryState {
                machines: Vec::new(),
                settings,
                lock,
            }),
        }
    }

    pub fn set_lock(&self, lock: WorkspaceLock) -> Result<(), OrbitError> {
        self.state()?.lock = lock;
        Ok(())
    }

    fn state(&self) -> Result<MutexGuard<'_, MemoryState>, OrbitError> {
        self.state
            .lock()
            .map_err(|_| OrbitError::internal("内存工作区状态不可用"))
    }
}

#[async_trait]
impl NodeRepository for MemoryWorkspaceStore {
    async fn list(&self) -> Result<Vec<Machine>, OrbitError> {
        Ok(self.state()?.machines.clone())
    }

    async fn get(&self, id: &MachineId) -> Result<Option<Machine>, OrbitError> {
        Ok(self
            .state()?
            .machines
            .iter()
            .find(|machine| &machine.id == id)
            .cloned())
    }

    async fn insert(&self, machine: Machine) -> Result<(), OrbitError> {
        let mut state = self.state()?;
        if state
            .machines
            .iter()
            .any(|existing| existing.id == machine.id)
        {
            return Err(OrbitError::conflict(format!(
                "节点标识已存在: {}",
                machine.id
            )));
        }
        state.machines.push(machine);
        Ok(())
    }

    async fn update(&self, machine: Machine) -> Result<bool, OrbitError> {
        let mut state = self.state()?;
        let Some(existing) = state
            .machines
            .iter_mut()
            .find(|existing| existing.id == machine.id)
        else {
            return Ok(false);
        };
        *existing = machine;
        Ok(true)
    }

    async fn delete(&self, id: &MachineId) -> Result<bool, OrbitError> {
        let mut state = self.state()?;
        let before = state.machines.len();
        state.machines.retain(|machine| &machine.id != id);
        Ok(state.machines.len() != before)
    }
}

#[async_trait]
impl WorkspaceStore for MemoryWorkspaceStore {
    async fn lock_state(&self) -> Result<WorkspaceLock, OrbitError> {
        Ok(self.state()?.lock)
    }

    async fn settings(&self) -> Result<WorkspaceSettings, OrbitError> {
        Ok(self.state()?.settings.clone())
    }

    async fn save_settings(&self, settings: WorkspaceSettings) -> Result<(), OrbitError> {
        self.state()?.settings = settings;
        Ok(())
    }
}
