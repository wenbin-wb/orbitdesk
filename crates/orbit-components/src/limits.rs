const KIB: usize = 1024;
const MIB: usize = 1024 * KIB;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentLimits {
    pub max_manifest_bytes: usize,
    pub max_package_bytes: usize,
    pub max_central_directory_bytes: usize,
    pub max_entries: usize,
    pub max_manifest_files: usize,
    pub max_single_file_bytes: u64,
    pub max_total_uncompressed_bytes: u64,
    pub max_path_bytes: usize,
    pub max_version_bytes: usize,
    pub max_component_id_bytes: usize,
    pub max_name_bytes: usize,
    pub max_description_bytes: usize,
    pub max_key_id_bytes: usize,
    pub max_key_note_bytes: usize,
    pub max_trust_bytes: usize,
    pub max_signature_bytes: usize,
    pub max_state_bytes: usize,
    pub max_compression_ratio: u64,
}

impl Default for ComponentLimits {
    fn default() -> Self {
        Self {
            max_manifest_bytes: MIB,
            max_package_bytes: 256 * MIB,
            max_central_directory_bytes: 8 * MIB,
            max_entries: 2048,
            max_manifest_files: 1024,
            max_single_file_bytes: 64 * MIB as u64,
            max_total_uncompressed_bytes: 256 * MIB as u64,
            max_path_bytes: 240,
            max_version_bytes: 64,
            max_component_id_bytes: 128,
            max_name_bytes: 256,
            max_description_bytes: 4096,
            max_key_id_bytes: 128,
            max_key_note_bytes: 512,
            max_trust_bytes: MIB,
            max_signature_bytes: 64 * KIB,
            max_state_bytes: 4 * MIB,
            max_compression_ratio: 250,
        }
    }
}
