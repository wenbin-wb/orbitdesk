use async_trait::async_trait;
use orbit_domain::{Machine, MachineId, OrbitError, WorkspaceLock, WorkspaceSettings};

#[async_trait]
pub trait NodeRepository: Send + Sync {
    async fn list(&self) -> Result<Vec<Machine>, OrbitError>;
    async fn get(&self, id: &MachineId) -> Result<Option<Machine>, OrbitError>;
    async fn insert(&self, machine: Machine) -> Result<(), OrbitError>;
    async fn update(&self, machine: Machine) -> Result<bool, OrbitError>;
    async fn delete(&self, id: &MachineId) -> Result<bool, OrbitError>;
}

#[async_trait]
pub trait WorkspaceStore: Send + Sync {
    async fn lock_state(&self) -> Result<WorkspaceLock, OrbitError>;
    async fn settings(&self) -> Result<WorkspaceSettings, OrbitError>;
    async fn save_settings(&self, settings: WorkspaceSettings) -> Result<(), OrbitError>;
}
