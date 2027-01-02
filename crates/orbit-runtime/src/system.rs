use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use orbit_domain::{Machine, MachineId};
use orbit_transport::{
    CommandOutput, DirectTcpIpConnector, SftpClient, SftpFileStat, SshConfig, SshConnection,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio_util::sync::CancellationToken;

use crate::browser::build_ssh_config;
use crate::error::RuntimeError;
use crate::runtime::NativeRuntime;

const INVENTORY_SCRIPT: &str = r#"printf 'HOST=%s\n' "$(hostname 2>/dev/null || uname -n)"
printf 'OS=%s\n' "$(. /etc/os-release 2>/dev/null && printf '%s' "$PRETTY_NAME" || uname -s)"
printf 'KERNEL=%s\n' "$(uname -sr 2>/dev/null)"
printf 'ARCH=%s\n' "$(uname -m 2>/dev/null)"
printf 'CORES=%s\n' "$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null)"
printf 'UPTIME=%s\n' "$(cut -d. -f1 /proc/uptime 2>/dev/null)"
printf 'LOAD=%s\n' "$(cut -d' ' -f1-3 /proc/loadavg 2>/dev/null)"
printf 'MEMTOTAL=%s\n' "$(awk '/^MemTotal:/{print $2*1024}' /proc/meminfo 2>/dev/null)"
printf 'MEMAVAILABLE=%s\n' "$(awk '/^MemAvailable:/{print $2*1024}' /proc/meminfo 2>/dev/null)"
printf 'DISKTOTAL=%s\n' "$(df -B1 / 2>/dev/null | awk 'NR==2{print $2}')"
printf 'DISKUSED=%s\n' "$(df -B1 / 2>/dev/null | awk 'NR==2{print $3}')"
printf 'IPS=%s\n' "$(hostname -I 2>/dev/null | tr -s ' ' ',')"
printf 'DNS=%s\n' "$(awk '/^[[:space:]]*nameserver[[:space:]]/{printf "%s,", $2}' /etc/resolv.conf 2>/dev/null | sed 's/,$//')"
printf 'SWAPTOTAL=%s\n' "$(awk '/^SwapTotal:/{print $2*1024}' /proc/meminfo 2>/dev/null)"
printf 'SWAPFREE=%s\n' "$(awk '/^SwapFree:/{print $2*1024}' /proc/meminfo 2>/dev/null)"
printf 'TIMEZONE=%s\n' "$(timedatectl show -p Timezone --value 2>/dev/null || cat /etc/timezone 2>/dev/null)"
printf 'NTP=%s\n' "$(timedatectl show -p NTPSynchronized --value 2>/dev/null)"
printf 'NOWUTC=%s\n' "$(date -u '+%Y-%m-%dT%H:%M:%SZ' 2>/dev/null)"
printf 'NOWUNIX=%s\n' "$(date -u '+%s' 2>/dev/null)"
printf 'CPUSTAT=%s\n' "$(awk '/^cpu /{t=0; for(i=2;i<=NF;i++){t+=$i; if(i>=5 && i<=8) idle+=$i} printf "%s,%s", t, idle}' /proc/stat 2>/dev/null)"
printf 'NETSTAT=%s\n' "$(awk -F: 'NR>2 {gsub(/ /,"",$1); if($1!="lo"){split($2,v," "); rx+=v[1]; tx+=v[9]}} END{if(NR>2) printf "%s,%s", rx+0, tx+0}' /proc/net/dev 2>/dev/null)"
printf 'DF_BEGIN\n'
if command -v findmnt >/dev/null 2>&1; then
  findmnt -rn -b -o SOURCE,FSTYPE,SIZE,USED,AVAIL,USE%,TARGET,OPTIONS 2>/dev/null | awk '$2 !~ /^(proc|sysfs|devtmpfs|devpts|cgroup|cgroup2|pstore|securityfs|debugfs|tracefs|configfs|fusectl|mqueue|hugetlbfs|autofs|binfmt_misc|rpc_pipefs|nsfs|tmpfs)$/ {opts=$8; ro=(opts ~ /(^|,)ro(,|$)/)?"ro":"rw"; print $1"|"$2"|"$3"|"$4"|"$5"|"$6"|"$7"|"ro}' | head -n 32
elif df -PB1 -T >/dev/null 2>&1; then
  df -PB1 -T 2>/dev/null | awk 'NR>1 {m=""; for(i=7;i<=NF;i++) m=m (i>7?" ":"") $i; print $1"|"$2"|"$3"|"$4"|"$5"|"$6"|m"|rw"}' | head -n 32
else
  df -Pk 2>/dev/null | awk 'NR>1 {m=""; for(i=6;i<=NF;i++) m=m (i>6?" ":"") $i; print $1"||"$2*1024"|"$3*1024"|"$4*1024"|"$5"|m"|rw"}' | head -n 32
fi
printf 'DF_END\n'
printf 'INODE_BEGIN\n'
df -Pi 2>/dev/null | awk 'NR>1 {m=""; for(i=6;i<=NF;i++) m=m (i>6?" ":"") $i; print $1"|"$2"|"$3"|"$4"|"$5"|m}' | head -n 32
printf 'INODE_END\n'
printf 'SWAPS_BEGIN\n'
if [ -r /proc/swaps ]; then
  awk 'NR>1 {print $1"|"$2"|"$3"|"$4}' /proc/swaps | head -n 16
fi
printf 'SWAPS_END\n'
printf 'LISTEN_BEGIN\n'
ss -ltnH 2>/dev/null | awk '{print $4}' | head -n 32
printf 'LISTEN_END\n'
printf 'ROUTE_BEGIN\n'
ip route show 2>/dev/null | head -n 16
printf 'ROUTE_END\n'
printf 'CONN_BEGIN\n'
if command -v ss >/dev/null 2>&1; then
  if ss -H -tunap >/dev/null 2>&1; then
    ss -H -tunap 2>/dev/null
  else
    ss -tunap 2>/dev/null | tail -n +2
  fi | head -n 64 | awk '{p=""; for(i=7;i<=NF;i++) p=p (i>7?" ":"") $i; print $1"|"$2"|"$5"|"$6"|"p}'
fi
printf 'CONN_END\n'
printf 'PROC_BEGIN\n'
ps -eo pid=,pcpu=,pmem=,comm= --sort=-pcpu 2>/dev/null | head -n 64
printf 'PROC_END\n'
printf 'UNITS_BEGIN\n'
systemctl --failed --no-legend --plain 2>/dev/null | head -n 12
printf 'UNITS_END\n'
printf 'SERVICES_BEGIN\n'
systemctl list-units --type=service --all --no-legend --plain --no-pager 2>/dev/null | head -n 64
printf 'SERVICES_END\n'
printf 'DOCKER_BEGIN\n'
docker ps -a --format '{{.Names}}|{{.Image}}|{{.Status}}' 2>/dev/null | head -n 32
printf 'DOCKER_END\n'
printf 'LVM_PV_BEGIN\n'
command -v pvs >/dev/null 2>&1 && pvs --noheadings --nosuffix --units b --separator '|' -o pv_name,vg_name,pv_size,pv_free 2>/dev/null | head -n 32
printf 'LVM_PV_END\n'
printf 'LVM_VG_BEGIN\n'
command -v vgs >/dev/null 2>&1 && vgs --noheadings --nosuffix --units b --separator '|' -o vg_name,vg_size,vg_free,pv_count,lv_count 2>/dev/null | head -n 32
printf 'LVM_VG_END\n'
printf 'LVM_LV_BEGIN\n'
command -v lvs >/dev/null 2>&1 && lvs --noheadings --nosuffix --units b --separator '|' -o lv_name,vg_name,lv_size,lv_attr,lv_path 2>/dev/null | head -n 64
printf 'LVM_LV_END\n'
printf 'LUKS_BEGIN\n'
lsblk -rn -o NAME,TYPE,FSTYPE,SIZE,MOUNTPOINTS 2>/dev/null | awk '$2=="crypt" || $3=="crypto_LUKS" {print $1"|"$2"|"$3"|"$4"|"$5}' | head -n 32
printf 'LUKS_END\n'
printf 'COMPOSE_BEGIN\n'
if docker compose version >/dev/null 2>&1; then
  docker compose ls --format '{{.Name}}|{{.Status}}|{{.ConfigFiles}}' 2>/dev/null | head -n 32
elif command -v docker-compose >/dev/null 2>&1; then
  docker-compose ls --format '{{.Name}}|{{.Status}}|{{.ConfigFiles}}' 2>/dev/null | head -n 32
fi
printf 'COMPOSE_END\n'
printf 'NETCFG_BEGIN\n'
if command -v netplan >/dev/null 2>&1 && ls /etc/netplan/*.yaml >/dev/null 2>&1; then
  printf 'netplan|'
  ls /etc/netplan/*.yaml 2>/dev/null | tr '\n' ',' | sed 's/,$//'
  printf '\n'
elif command -v nmcli >/dev/null 2>&1; then
  nmcli -t -f NAME,TYPE,DEVICE connection show --active 2>/dev/null | head -n 16 | sed 's/^/networkmanager|/'
elif command -v networkctl >/dev/null 2>&1; then
  networkctl list --no-legend 2>/dev/null | head -n 16 | sed 's/^/systemd-networkd|/'
elif [ -d /etc/network ]; then
  printf 'ifupdown|/etc/network/interfaces\n'
else
  printf 'unknown|未检测到受支持的网络配置后端\n'
fi
printf 'NETCFG_END\n'
printf 'IFACE_BEGIN\n'
ip -o link show 2>/dev/null | awk '{
  name=$2; sub(/:$/,"",name); sub(/@.*/,"",name);
  state=""; mac=""; mtu="";
  for(i=1;i<=NF;i++) {
    if($i=="state") state=$(i+1);
    if($i=="mtu") mtu=$(i+1);
    if($i=="link/ether" || $i=="link/loopback") mac=$(i+1);
  }
  print name"|"state"|"mac"|"mtu
}' | head -n 64
printf 'IFACE_END\n'
printf 'IFACE_ADDR_BEGIN\n'
ip -o -4 addr show scope global 2>/dev/null | awk '{name=$2; sub(/:$/,"",name); print name"|4|"$4}' | head -n 128
ip -o -6 addr show scope global 2>/dev/null | awk '{name=$2; sub(/:$/,"",name); print name"|6|"$4}' | head -n 128
printf 'IFACE_ADDR_END\n'
printf 'VLAN_BEGIN\n'
ip -o -d link show type vlan 2>/dev/null | awk '{
  raw=$2; sub(/:$/,"",raw);
  name=raw; parent="";
  if(index(raw,"@")>0) {name=substr(raw,1,index(raw,"@")-1); parent=substr(raw,index(raw,"@")+1)}
  id="";
  for(i=1;i<=NF;i++) if($i=="vlan" && $(i+1)=="id") id=$(i+2);
  print name"|"parent"|"id
}' | head -n 32
printf 'VLAN_END\n'
printf 'NM_ACTIVE_BEGIN\n'
if command -v nmcli >/dev/null 2>&1; then
  nmcli -t -f NAME,DEVICE,TYPE connection show --active 2>/dev/null | head -n 32 | while IFS= read -r line; do
    name=${line%%:*}
    method=$(nmcli -t -f ipv4.method connection show "$name" 2>/dev/null | head -n 1)
    printf '%s|%s\n' "$line" "$method"
  done
fi
printf 'NM_ACTIVE_END\n'
printf 'NETMAP_BEGIN\n'
if command -v netplan >/dev/null 2>&1; then
  for file in /etc/netplan/*.yaml /etc/netplan/*.yml; do
    [ -r "$file" ] || continue
    for iface in $(ip -o link show 2>/dev/null | awk '{name=$2; sub(/:$/,"",name); sub(/@.*/,"",name); print name}' | head -n 64); do
      grep -q "^[[:space:]]*${iface}:" "$file" 2>/dev/null && printf '%s|%s\n' "$iface" "$file"
    done
  done | head -n 64
fi
printf 'NETMAP_END\n'
printf 'NETWORKD_BEGIN\n'
if command -v networkctl >/dev/null 2>&1; then
  networkctl list --no-legend 2>/dev/null | awk '{print $2}' | head -n 64
fi
printf 'NETWORKD_END\n'
printf 'NETWORKD_MAP_BEGIN\n'
if command -v networkctl >/dev/null 2>&1; then
  for iface in $(networkctl list --no-legend 2>/dev/null | awk '{print $2}' | head -n 64); do
    networkctl cat "$iface" 2>/dev/null | awk -v iface="$iface" '/^# \/etc\/systemd\/network\// {sub(/^# /, ""); print iface"|"$0}' | head -n 8
  done | head -n 64
fi
printf 'NETWORKD_MAP_END\n'
printf 'THREADS_BEGIN\n'
ps -eLo pid=,ppid=,tid=,pcpu=,stat=,comm= --sort=-pcpu 2>/dev/null | head -n 20
printf 'THREADS_END\n'
printf 'LOG_BEGIN\n'
if command -v journalctl >/dev/null 2>&1; then
  journalctl -n 80 --no-pager -o short-iso 2>/dev/null
elif [ -r /var/log/syslog ]; then
  tail -n 80 /var/log/syslog 2>/dev/null
elif [ -r /var/log/messages ]; then
  tail -n 80 /var/log/messages 2>/dev/null
elif [ -r /var/log/auth.log ]; then
  tail -n 80 /var/log/auth.log 2>/dev/null
fi
printf '\nLOG_END\n'
"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListeningPort {
    pub address: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
    pub pid: u32,
    pub cpu: String,
    pub memory: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerInfo {
    pub name: String,
    pub image: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteInfo {
    pub destination: String,
    pub gateway: Option<String>,
    pub interface: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountInfo {
    pub source: String,
    pub fs_type: String,
    pub target: String,
    pub size: Option<u64>,
    pub used: Option<u64>,
    pub available: Option<u64>,
    pub usage_percent: Option<u8>,
    pub read_only: bool,
    pub inodes: Option<u64>,
    pub inodes_used: Option<u64>,
    pub inodes_percent: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwapDevice {
    pub path: String,
    pub kind: String,
    pub size: u64,
    pub used: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceInfo {
    pub unit: String,
    pub load: String,
    pub active: String,
    pub sub: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkConnection {
    pub protocol: String,
    pub state: String,
    pub local: String,
    pub peer: String,
    pub process: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LvmPhysicalVolume {
    pub device: String,
    pub volume_group: String,
    pub size: u64,
    pub free: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LvmVolumeGroup {
    pub name: String,
    pub size: u64,
    pub free: u64,
    pub physical_volumes: u32,
    pub logical_volumes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LvmLogicalVolume {
    pub name: String,
    pub volume_group: String,
    pub size: u64,
    pub attributes: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LuksVolume {
    pub name: String,
    pub kind: String,
    pub filesystem: String,
    pub size: u64,
    pub mountpoint: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeProject {
    pub name: String,
    pub status: String,
    pub config_files: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadInfo {
    pub pid: u32,
    pub parent_pid: u32,
    pub tid: u32,
    pub cpu: String,
    pub state: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NetworkInterfaceConfig {
    pub name: String,
    pub state: String,
    pub mac_address: Option<String>,
    pub mtu: Option<u32>,
    pub addresses: Vec<String>,
    pub gateway: Option<String>,
    pub dns_servers: Vec<String>,
    pub dhcp: Option<bool>,
    pub backend: Option<String>,
    pub profile: Option<String>,
    pub config_file: Option<String>,
    pub parent: Option<String>,
    pub vlan_id: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkVlan {
    pub interface: String,
    pub parent: String,
    pub vlan_id: u16,
}

impl NetworkInterfaceConfig {
    pub fn is_dhcp(&self) -> Option<bool> {
        self.dhcp
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SystemMetricSample {
    pub captured_at_unix: u64,
    pub cpu_load_1m: Option<f32>,
    pub cpu_usage_percent: Option<u8>,
    pub memory_used: Option<u64>,
    pub memory_total: Option<u64>,
    pub memory_percent: Option<u8>,
    pub disk_used: Option<u64>,
    pub disk_total: Option<u64>,
    pub disk_percent: Option<u8>,
    pub network_rx_bytes: Option<u64>,
    pub network_tx_bytes: Option<u64>,
    pub network_rx_rate: Option<u64>,
    pub network_tx_rate: Option<u64>,
    pub cpu_total_ticks: Option<u64>,
    pub cpu_idle_ticks: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemAlertLevel {
    Warning,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemAlertKind {
    Cpu,
    Memory,
    Disk,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemAlert {
    pub kind: SystemAlertKind,
    pub level: SystemAlertLevel,
    pub metric_percent: u8,
    pub threshold_percent: u8,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemAlertThresholds {
    pub cpu_percent: u8,
    pub memory_percent: u8,
    pub disk_percent: u8,
}

impl Default for SystemAlertThresholds {
    fn default() -> Self {
        Self {
            cpu_percent: 80,
            memory_percent: 85,
            disk_percent: 85,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SystemMonitorSnapshot {
    pub node_id: String,
    pub hostname: String,
    pub sampled_at_unix: Option<u64>,
    pub samples: Vec<SystemMetricSample>,
    pub alerts: Vec<SystemAlert>,
    pub thresholds: SystemAlertThresholds,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SystemHostMonitorSummary {
    pub node_id: String,
    pub hostname: String,
    pub sampled_at_unix: u64,
    pub sample_count: usize,
    pub latest: SystemMetricSample,
    pub alerts: Vec<SystemAlert>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SystemMonitorOverview {
    pub generated_at_unix: u64,
    pub hosts: Vec<SystemHostMonitorSummary>,
    pub active_alert_count: usize,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SystemInventory {
    pub hostname: String,
    pub os: String,
    pub kernel: String,
    pub arch: String,
    pub cpu_cores: Option<u32>,
    pub uptime_seconds: Option<u64>,
    pub load_average: Option<(f32, f32, f32)>,
    pub memory_total: Option<u64>,
    pub memory_available: Option<u64>,
    pub disk_total: Option<u64>,
    pub disk_used: Option<u64>,
    pub ip_addresses: Vec<String>,
    pub dns_servers: Vec<String>,
    pub routes: Vec<RouteInfo>,
    pub swap_total: Option<u64>,
    pub swap_free: Option<u64>,
    pub timezone: Option<String>,
    pub ntp_synchronized: Option<bool>,
    pub current_time_utc: Option<String>,
    pub listening_ports: Vec<ListeningPort>,
    pub connections: Vec<NetworkConnection>,
    pub processes: Vec<ProcessInfo>,
    pub failed_units: Vec<String>,
    pub services: Vec<ServiceInfo>,
    pub containers: Vec<ContainerInfo>,
    pub lvm_physical_volumes: Vec<LvmPhysicalVolume>,
    pub lvm_volume_groups: Vec<LvmVolumeGroup>,
    pub lvm_logical_volumes: Vec<LvmLogicalVolume>,
    pub luks_volumes: Vec<LuksVolume>,
    pub compose_projects: Vec<ComposeProject>,
    pub network_backends: Vec<String>,
    pub network_interfaces: Vec<NetworkInterfaceConfig>,
    pub network_vlans: Vec<NetworkVlan>,
    pub threads: Vec<ThreadInfo>,
    pub mounts: Vec<MountInfo>,
    pub swap_devices: Vec<SwapDevice>,
    pub recent_logs: Vec<String>,
    pub captured_at_unix: Option<u64>,
    pub cpu_total_ticks: Option<u64>,
    pub cpu_idle_ticks: Option<u64>,
    pub network_rx_bytes: Option<u64>,
    pub network_tx_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkConfigBackend {
    NetworkManager,
    Netplan,
    SystemdNetworkd,
}

impl NetworkConfigBackend {
    pub const fn label(self) -> &'static str {
        match self {
            Self::NetworkManager => "NetworkManager",
            Self::Netplan => "netplan",
            Self::SystemdNetworkd => "systemd-networkd",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkAddressConfig {
    Dhcp,
    Static {
        addresses: Vec<String>,
        gateway: Option<String>,
        dns_servers: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkApplyPlan {
    pub backend: NetworkConfigBackend,
    pub interface: String,
    pub connection_name: Option<String>,
    pub address: NetworkAddressConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComposeSnapshotReason {
    Manual,
    PreRestore,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposeSnapshotFileSummary {
    pub path: String,
    pub size: usize,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposeContainerSnapshot {
    pub name: String,
    pub service: String,
    pub image: String,
    pub status: String,
    pub running: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposeServiceSnapshot {
    pub name: String,
    pub declared: bool,
    pub configured_image: Option<String>,
    pub containers: Vec<ComposeContainerSnapshot>,
}

impl ComposeServiceSnapshot {
    pub fn running(&self) -> bool {
        self.containers.iter().any(|container| container.running)
    }

    pub fn container_images(&self) -> Vec<String> {
        let mut images = self
            .containers
            .iter()
            .map(|container| container.image.clone())
            .collect::<Vec<_>>();
        images.sort();
        images.dedup();
        images
    }

    pub fn container_statuses(&self) -> Vec<String> {
        self.containers
            .iter()
            .map(|container| container.status.clone())
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposeSnapshotSummary {
    pub id: String,
    pub machine_id: String,
    pub project: String,
    pub captured_at_unix: u64,
    pub reason: ComposeSnapshotReason,
    pub project_status: String,
    pub config_files: Vec<ComposeSnapshotFileSummary>,
    pub services: Vec<ComposeServiceSnapshot>,
    pub total_config_bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComposeFileChangeKind {
    Added,
    Removed,
    Modified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposeConfigFileDiff {
    pub path: String,
    pub kind: ComposeFileChangeKind,
    pub added_lines: usize,
    pub removed_lines: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposeServiceDiff {
    pub service: String,
    pub configured_image_before: Option<String>,
    pub configured_image_after: Option<String>,
    pub images_before: Vec<String>,
    pub images_after: Vec<String>,
    pub statuses_before: Vec<String>,
    pub statuses_after: Vec<String>,
    pub running_before: bool,
    pub running_after: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposeSnapshotDiff {
    pub project: String,
    pub base_snapshot_id: String,
    pub target_snapshot_id: Option<String>,
    pub base_captured_at_unix: u64,
    pub target_captured_at_unix: u64,
    pub config_changes: Vec<ComposeConfigFileDiff>,
    pub services_added: Vec<String>,
    pub services_removed: Vec<String>,
    pub service_changes: Vec<ComposeServiceDiff>,
}

impl ComposeSnapshotDiff {
    pub fn has_changes(&self) -> bool {
        !self.config_changes.is_empty()
            || !self.services_added.is_empty()
            || !self.services_removed.is_empty()
            || !self.service_changes.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemOperation {
    StartService {
        unit: String,
    },
    StopService {
        unit: String,
    },
    RestartService {
        unit: String,
    },
    StartContainer {
        name: String,
    },
    StopContainer {
        name: String,
    },
    RestartContainer {
        name: String,
    },
    SignalProcess {
        pid: u32,
        force: bool,
    },
    SetNtp {
        enabled: bool,
    },
    UnmountFilesystem {
        target: String,
    },
    SwapOff {
        device: String,
    },
    MountFilesystem {
        source: String,
        target: String,
        filesystem: Option<String>,
    },
    ActivateLvm {
        volume_group: String,
        logical_volume: String,
    },
    DeactivateLvm {
        volume_group: String,
        logical_volume: String,
    },
    CloseLuks {
        name: String,
    },
    StartCompose {
        project: String,
        config_files: String,
    },
    StopCompose {
        project: String,
    },
    RestartCompose {
        project: String,
    },
    SetTimezone {
        timezone: String,
    },
    ApplyNetworkConfig(NetworkApplyPlan),
    RestoreComposeSnapshot {
        project: String,
        config_files: String,
        snapshot_id: String,
    },
}

impl SystemOperation {
    pub fn label(&self) -> String {
        match self {
            Self::StartService { unit } => format!("启动服务 {unit}"),
            Self::StopService { unit } => format!("停止服务 {unit}"),
            Self::RestartService { unit } => format!("重启服务 {unit}"),
            Self::StartContainer { name } => format!("启动容器 {name}"),
            Self::StopContainer { name } => format!("停止容器 {name}"),
            Self::RestartContainer { name } => format!("重启容器 {name}"),
            Self::SignalProcess { pid, force } => {
                if *force {
                    format!("强制终止进程 {pid}")
                } else {
                    format!("终止进程 {pid}")
                }
            }
            Self::SetNtp { enabled } => {
                if *enabled {
                    "开启 NTP 时间同步".to_owned()
                } else {
                    "关闭 NTP 时间同步".to_owned()
                }
            }
            Self::UnmountFilesystem { target } => format!("卸载文件系统 {target}"),
            Self::SwapOff { device } => format!("关闭 Swap {device}"),
            Self::MountFilesystem {
                source,
                target,
                filesystem,
            } => match filesystem {
                Some(filesystem) => format!("挂载 {source} → {target} ({filesystem})"),
                None => format!("挂载 {source} → {target}"),
            },
            Self::ActivateLvm {
                volume_group,
                logical_volume,
            } => format!("激活 LVM 逻辑卷 {volume_group}/{logical_volume}"),
            Self::DeactivateLvm {
                volume_group,
                logical_volume,
            } => format!("停用 LVM 逻辑卷 {volume_group}/{logical_volume}"),
            Self::CloseLuks { name } => format!("关闭 LUKS 映射 {name}"),
            Self::StartCompose { project, .. } => format!("启动 Compose 项目 {project}"),
            Self::StopCompose { project } => format!("停止 Compose 项目 {project}"),
            Self::RestartCompose { project } => format!("重启 Compose 项目 {project}"),
            Self::SetTimezone { timezone } => format!("设置系统时区 {timezone}"),
            Self::ApplyNetworkConfig(plan) => format!(
                "应用 {} 网络配置 {}（失败或失联自动回滚）",
                plan.backend.label(),
                plan.interface
            ),
            Self::RestoreComposeSnapshot {
                project,
                snapshot_id,
                ..
            } => format!("回滚 Compose 项目 {project} 到快照 {snapshot_id}"),
        }
    }

    pub fn validate(&self) -> Result<(), RuntimeError> {
        self.command().map(|_| ())
    }

    fn command(&self) -> Result<String, RuntimeError> {
        let command = match self {
            Self::StartService { unit } => {
                validate_systemd_unit(unit)?;
                format!("systemctl start {unit}")
            }
            Self::StopService { unit } => {
                validate_systemd_unit(unit)?;
                format!("systemctl stop {unit}")
            }
            Self::RestartService { unit } => {
                validate_systemd_unit(unit)?;
                format!("systemctl restart {unit}")
            }
            Self::StartContainer { name } => {
                validate_container_name(name)?;
                format!("docker start {name}")
            }
            Self::StopContainer { name } => {
                validate_container_name(name)?;
                format!("docker stop {name}")
            }
            Self::RestartContainer { name } => {
                validate_container_name(name)?;
                format!("docker restart {name}")
            }
            Self::SignalProcess { pid, force } => {
                if *pid <= 1 {
                    return Err(RuntimeError::InvalidArgument(
                        "拒绝向系统关键进程发送信号".to_owned(),
                    ));
                }
                format!("kill -{} {pid}", if *force { "KILL" } else { "TERM" })
            }
            Self::SetNtp { enabled } => {
                format!(
                    "timedatectl set-ntp {}",
                    if *enabled { "true" } else { "false" }
                )
            }
            Self::UnmountFilesystem { target } => {
                validate_unmount_target(target)?;
                format!("umount {}", shell_quote(target))
            }
            Self::SwapOff { device } => {
                validate_swap_device(device)?;
                format!("swapoff {}", shell_quote(device))
            }
            Self::MountFilesystem {
                source,
                target,
                filesystem,
            } => {
                validate_mount_source(source)?;
                validate_unmount_target(target)?;
                let mut command = String::from("mount");
                if let Some(filesystem) = filesystem {
                    validate_filesystem_type(filesystem)?;
                    command.push_str(&format!(" -t {filesystem}"));
                }
                command.push_str(&format!(" {} {}", shell_quote(source), shell_quote(target)));
                command
            }
            Self::ActivateLvm {
                volume_group,
                logical_volume,
            } => {
                validate_lvm_component(volume_group, "LVM 卷组")?;
                validate_lvm_component(logical_volume, "LVM 逻辑卷")?;
                format!("lvchange -ay {volume_group}/{logical_volume}")
            }
            Self::DeactivateLvm {
                volume_group,
                logical_volume,
            } => {
                validate_lvm_component(volume_group, "LVM 卷组")?;
                validate_lvm_component(logical_volume, "LVM 逻辑卷")?;
                format!("lvchange -an {volume_group}/{logical_volume}")
            }
            Self::CloseLuks { name } => {
                validate_luks_mapping(name)?;
                format!("cryptsetup close {name}")
            }
            Self::StartCompose {
                project,
                config_files,
            } => {
                validate_compose_project(project)?;
                let files = config_files
                    .split(',')
                    .map(str::trim)
                    .filter(|file| !file.is_empty())
                    .collect::<Vec<_>>();
                if files.is_empty() || files.len() > 8 {
                    return Err(RuntimeError::InvalidArgument(
                        "Compose 配置路径数量无效".to_owned(),
                    ));
                }
                let mut command = String::from("docker compose");
                for file in files {
                    validate_remote_path(file, "Compose 配置")?;
                    command.push_str(&format!(" -f {}", shell_quote(file)));
                }
                command.push_str(&format!(" -p {project} up -d"));
                command
            }
            Self::StopCompose { project } => {
                validate_compose_project(project)?;
                format!("docker compose -p {project} stop")
            }
            Self::RestartCompose { project } => {
                validate_compose_project(project)?;
                format!("docker compose -p {project} restart")
            }
            Self::SetTimezone { timezone } => {
                validate_timezone(timezone)?;
                format!("timedatectl set-timezone {timezone}")
            }
            Self::ApplyNetworkConfig(plan) => build_network_apply_script(plan)?,
            Self::RestoreComposeSnapshot { .. } => {
                return Err(RuntimeError::InvalidArgument(
                    "Compose 快照恢复必须通过受管事务执行".to_owned(),
                ));
            }
        };
        Ok(command)
    }
}

fn validate_systemd_unit(unit: &str) -> Result<(), RuntimeError> {
    let valid = unit.len() <= 128
        && !unit.starts_with('-')
        && unit.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'@' | b':' | b'-')
        })
        && [".service", ".socket", ".mount", ".timer", ".path", ".scope"]
            .iter()
            .any(|suffix| unit.ends_with(suffix) && unit.len() > suffix.len());
    if !valid {
        return Err(RuntimeError::InvalidArgument(
            "systemd 单元名称无效".to_owned(),
        ));
    }
    Ok(())
}

fn validate_container_name(name: &str) -> Result<(), RuntimeError> {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return Err(RuntimeError::InvalidArgument(
            "Docker 容器名称无效".to_owned(),
        ));
    };
    let valid = name.len() <= 128
        && first.is_ascii_alphanumeric()
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'));
    if !valid {
        return Err(RuntimeError::InvalidArgument(
            "Docker 容器名称无效".to_owned(),
        ));
    }
    Ok(())
}

fn validate_remote_path(value: &str, description: &str) -> Result<(), RuntimeError> {
    let valid = !value.is_empty()
        && value.len() <= 512
        && value.starts_with('/')
        && !value.chars().any(char::is_control)
        && !value.split('/').any(|part| part == "." || part == "..");
    if !valid {
        return Err(RuntimeError::InvalidArgument(format!(
            "{description}路径无效"
        )));
    }
    Ok(())
}

fn validate_unmount_target(target: &str) -> Result<(), RuntimeError> {
    validate_remote_path(target, "挂载点")?;
    let normalized = target.trim_end_matches('/');
    let protected = [
        "",
        "/boot",
        "/boot/efi",
        "/dev",
        "/etc",
        "/home",
        "/proc",
        "/root",
        "/run",
        "/sys",
        "/usr",
        "/var",
    ];
    if protected.contains(&normalized) {
        return Err(RuntimeError::InvalidArgument(
            "拒绝卸载系统关键挂载点".to_owned(),
        ));
    }
    Ok(())
}

fn validate_swap_device(device: &str) -> Result<(), RuntimeError> {
    validate_remote_path(device, "Swap 设备")?;
    if device == "/" {
        return Err(RuntimeError::InvalidArgument(
            "Swap 设备路径无效".to_owned(),
        ));
    }
    Ok(())
}

fn validate_mount_source(source: &str) -> Result<(), RuntimeError> {
    let valid_prefix = source.starts_with("/dev/")
        || source.starts_with("UUID=")
        || source.starts_with("PARTUUID=")
        || source.starts_with("LABEL=");
    if !valid_prefix
        || source.len() > 512
        || source.chars().any(|character| {
            character.is_control()
                || character.is_whitespace()
                || matches!(character, '\'' | '"' | ';' | '&' | '|' | '$' | '`')
        })
    {
        return Err(RuntimeError::InvalidArgument(
            "挂载源必须是 /dev 路径、UUID、PARTUUID 或 LABEL".to_owned(),
        ));
    }
    Ok(())
}

fn validate_filesystem_type(filesystem: &str) -> Result<(), RuntimeError> {
    if filesystem.is_empty()
        || filesystem.len() > 32
        || !filesystem
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    {
        return Err(RuntimeError::InvalidArgument("文件系统类型无效".to_owned()));
    }
    Ok(())
}

fn validate_lvm_component(value: &str, description: &str) -> Result<(), RuntimeError> {
    let mut chars = value.chars();
    if value.len() > 127
        || !chars
            .next()
            .is_some_and(|character| character.is_ascii_alphanumeric())
        || !chars.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '+' | '-')
        })
    {
        return Err(RuntimeError::InvalidArgument(format!(
            "{description}名称无效"
        )));
    }
    Ok(())
}

fn validate_luks_mapping(name: &str) -> Result<(), RuntimeError> {
    let mut chars = name.chars();
    if name.len() > 127
        || !chars
            .next()
            .is_some_and(|character| character.is_ascii_alphanumeric())
        || !chars.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '+' | '-')
        })
    {
        return Err(RuntimeError::InvalidArgument(
            "LUKS 映射名称无效".to_owned(),
        ));
    }
    Ok(())
}

fn validate_compose_project(project: &str) -> Result<(), RuntimeError> {
    validate_container_name(project)
        .map_err(|_| RuntimeError::InvalidArgument("Docker Compose 项目名称无效".to_owned()))
}

fn validate_timezone(timezone: &str) -> Result<(), RuntimeError> {
    if timezone.is_empty()
        || timezone.len() > 64
        || timezone.contains("..")
        || !timezone
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_alphabetic())
        || !timezone.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '/' | '_' | '+' | '-')
        })
    {
        return Err(RuntimeError::InvalidArgument("系统时区名称无效".to_owned()));
    }
    Ok(())
}

fn validate_network_interface(interface: &str) -> Result<(), RuntimeError> {
    let mut bytes = interface.bytes();
    let valid = (1..=15).contains(&interface.len())
        && bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
        && !matches!(interface, "lo" | "all" | "default" | "." | "..");
    if !valid {
        return Err(RuntimeError::InvalidArgument("网络接口名称无效".to_owned()));
    }
    Ok(())
}

fn validate_network_profile(profile: &str) -> Result<(), RuntimeError> {
    let valid = !profile.is_empty()
        && profile.len() <= 128
        && !profile.starts_with('-')
        && !profile.chars().any(char::is_control);
    if !valid {
        return Err(RuntimeError::InvalidArgument(
            "NetworkManager 连接配置名称无效".to_owned(),
        ));
    }
    Ok(())
}

fn parse_network_cidr(value: &str) -> Result<(IpAddr, u8), RuntimeError> {
    let (address, prefix) = value
        .split_once('/')
        .ok_or_else(|| RuntimeError::InvalidArgument("静态地址必须使用 CIDR 格式".to_owned()))?;
    let address = address
        .parse::<IpAddr>()
        .map_err(|_| RuntimeError::InvalidArgument("静态地址的 IP 部分无效".to_owned()))?;
    let prefix = prefix
        .parse::<u8>()
        .map_err(|_| RuntimeError::InvalidArgument("静态地址的前缀长度无效".to_owned()))?;
    let maximum = if address.is_ipv4() { 32 } else { 128 };
    if !(1..=maximum).contains(&prefix) {
        return Err(RuntimeError::InvalidArgument(
            "静态地址的前缀长度无效".to_owned(),
        ));
    }
    validate_usable_network_address(address)?;
    Ok((address, prefix))
}

fn validate_usable_network_address(address: IpAddr) -> Result<(), RuntimeError> {
    let invalid = match address {
        IpAddr::V4(address) => {
            address.is_unspecified()
                || address.is_multicast()
                || address.is_broadcast()
                || address.is_loopback()
        }
        IpAddr::V6(address) => {
            address.is_unspecified() || address.is_multicast() || address.is_loopback()
        }
    };
    if invalid {
        return Err(RuntimeError::InvalidArgument(
            "网络地址不能是未指定、多播、回环或广播地址".to_owned(),
        ));
    }
    Ok(())
}

fn validate_network_gateway(gateway: &str, ipv6: bool) -> Result<(), RuntimeError> {
    let address = gateway
        .parse::<IpAddr>()
        .map_err(|_| RuntimeError::InvalidArgument("网络网关地址无效".to_owned()))?;
    if address.is_ipv6() != ipv6 {
        return Err(RuntimeError::InvalidArgument(
            "网络网关必须与静态地址使用相同协议族".to_owned(),
        ));
    }
    validate_usable_network_address(address)
}

type NormalizedNetworkPlan = (String, Vec<String>, Option<String>, Vec<String>, bool);

fn normalize_network_plan(plan: &NetworkApplyPlan) -> Result<NormalizedNetworkPlan, RuntimeError> {
    validate_network_interface(&plan.interface)?;
    match plan.backend {
        NetworkConfigBackend::NetworkManager => {
            let profile = plan.connection_name.as_deref().ok_or_else(|| {
                RuntimeError::InvalidArgument("NetworkManager 配置需要指定已有连接名称".to_owned())
            })?;
            validate_network_profile(profile)?;
        }
        NetworkConfigBackend::Netplan | NetworkConfigBackend::SystemdNetworkd => {
            if plan.connection_name.is_some() {
                return Err(RuntimeError::InvalidArgument(
                    "只有 NetworkManager 配置可以指定连接名称".to_owned(),
                ));
            }
        }
    }
    match &plan.address {
        NetworkAddressConfig::Dhcp => {
            Ok((plan.interface.clone(), Vec::new(), None, Vec::new(), true))
        }
        NetworkAddressConfig::Static {
            addresses,
            gateway,
            dns_servers,
        } => {
            if addresses.is_empty() || addresses.len() > 8 {
                return Err(RuntimeError::InvalidArgument(
                    "静态地址数量必须在 1 到 8 之间".to_owned(),
                ));
            }
            let mut normalized = Vec::with_capacity(addresses.len());
            let mut ipv6 = None;
            for value in addresses {
                let (address, prefix) = parse_network_cidr(value)?;
                let current_ipv6 = address.is_ipv6();
                if ipv6.is_some_and(|family| family != current_ipv6) {
                    return Err(RuntimeError::InvalidArgument(
                        "静态地址不能混合 IPv4 与 IPv6".to_owned(),
                    ));
                }
                ipv6 = Some(current_ipv6);
                let rendered = format!("{address}/{prefix}");
                if normalized.iter().any(|existing| existing == &rendered) {
                    return Err(RuntimeError::InvalidArgument("静态地址不能重复".to_owned()));
                }
                normalized.push(rendered);
            }
            let is_ipv6 = ipv6.unwrap_or(false);
            if let Some(gateway) = gateway {
                validate_network_gateway(gateway, is_ipv6)?;
            }
            if dns_servers.len() > 8 {
                return Err(RuntimeError::InvalidArgument(
                    "DNS 服务器数量不能超过 8 个".to_owned(),
                ));
            }
            let mut normalized_dns = Vec::with_capacity(dns_servers.len());
            for server in dns_servers {
                let address = server
                    .parse::<IpAddr>()
                    .map_err(|_| RuntimeError::InvalidArgument("DNS 服务器地址无效".to_owned()))?;
                validate_usable_network_address(address)?;
                let rendered = address.to_string();
                if normalized_dns.iter().any(|existing| existing == &rendered) {
                    return Err(RuntimeError::InvalidArgument(
                        "DNS 服务器不能重复".to_owned(),
                    ));
                }
                normalized_dns.push(rendered);
            }
            Ok((
                plan.interface.clone(),
                normalized,
                gateway.clone(),
                normalized_dns,
                false,
            ))
        }
    }
}

pub fn validate_network_apply_plan(plan: &NetworkApplyPlan) -> Result<(), RuntimeError> {
    normalize_network_plan(plan).map(|_| ())
}

fn build_network_apply_script(plan: &NetworkApplyPlan) -> Result<String, RuntimeError> {
    let (interface, addresses, gateway, dns_servers, dhcp) = normalize_network_plan(plan)?;
    let target = match plan.backend {
        NetworkConfigBackend::NetworkManager => None,
        NetworkConfigBackend::Netplan => {
            Some(format!("/etc/netplan/90-orbitdesk-{interface}.yaml"))
        }
        NetworkConfigBackend::SystemdNetworkd => Some(format!(
            "/etc/systemd/network/10-orbitdesk-{interface}.network"
        )),
    };

    let mut rollback = String::new();
    rollback.push_str("#!/bin/sh\nBACKUP_DIR=\"$1\"\n");
    let mut apply = String::new();
    let backend_kind = match plan.backend {
        NetworkConfigBackend::NetworkManager => {
            let profile = plan.connection_name.as_deref().unwrap_or_default();
            let profile_arg = shell_quote(profile);
            let interface_arg = shell_quote(&interface);
            apply.push_str(&format!(
                "command -v nmcli >/dev/null 2>&1 || fail \"NETWORK_BACKEND_MISSING: 未找到 nmcli\"\n\
                 nmcli connection show {profile_arg} >/dev/null 2>&1 || fail \"NETWORK_PROFILE_MISSING: 未找到指定 NetworkManager 连接\"\n\
                 ip link show dev {interface_arg} >/dev/null 2>&1 || fail \"NETWORK_INTERFACE_MISSING: 网络接口不存在\"\n\
                 for field in ipv4.method ipv4.addresses ipv4.gateway ipv4.dns ipv4.ignore-auto-dns ipv4.never-default; do\n  \
                   nmcli -g \"$field\" connection show {profile_arg} > \"$BACKUP_DIR/nm-$field\" 2>/dev/null || : > \"$BACKUP_DIR/nm-$field\"\n\
                 done\n"
            ));
            rollback.push_str(&format!(
                "PROFILE={profile_arg}\nIFACE={interface_arg}\n\
                 old_method=$(cat \"$BACKUP_DIR/nm-ipv4.method\" 2>/dev/null || true)\n\
                 old_addresses=$(cat \"$BACKUP_DIR/nm-ipv4.addresses\" 2>/dev/null || true)\n\
                 old_gateway=$(cat \"$BACKUP_DIR/nm-ipv4.gateway\" 2>/dev/null || true)\n\
                 old_dns=$(cat \"$BACKUP_DIR/nm-ipv4.dns\" 2>/dev/null || true)\n\
                 old_ignore=$(cat \"$BACKUP_DIR/nm-ipv4.ignore-auto-dns\" 2>/dev/null || true)\n\
                 old_never=$(cat \"$BACKUP_DIR/nm-ipv4.never-default\" 2>/dev/null || true)\n\
                 nmcli connection modify \"$PROFILE\" ipv4.method \"$old_method\" ipv4.addresses \"$old_addresses\" ipv4.gateway \"$old_gateway\" ipv4.dns \"$old_dns\" ipv4.ignore-auto-dns \"$old_ignore\" ipv4.never-default \"$old_never\" >/dev/null 2>&1 || true\n\
                 nmcli --wait 20 connection up \"$PROFILE\" ifname \"$IFACE\" >/dev/null 2>&1 || true\n"
            ));
            if dhcp {
                apply.push_str(&format!(
                    "nmcli connection modify {profile_arg} ipv4.method auto ipv4.addresses \"\" ipv4.gateway \"\" ipv4.dns \"\" ipv4.ignore-auto-dns no ipv4.never-default no\n\
                     nmcli --wait 20 connection up {profile_arg} ifname {interface_arg}\n"
                ));
            } else {
                let address_list = addresses.join(",");
                let gateway_value = gateway.as_deref().unwrap_or("");
                let dns_list = dns_servers.join(",");
                apply.push_str(&format!(
                    "nmcli connection modify {profile_arg} ipv4.method manual ipv4.addresses {addresses_arg} ipv4.gateway {gateway_arg} ipv4.dns {dns_arg} ipv4.ignore-auto-dns {ignore_arg} ipv4.never-default no\n\
                     nmcli --wait 20 connection up {profile_arg} ifname {interface_arg}\n",
                    addresses_arg = shell_quote(&address_list),
                    gateway_arg = shell_quote(gateway_value),
                    dns_arg = shell_quote(&dns_list),
                    ignore_arg = shell_quote(if dns_servers.is_empty() { "no" } else { "yes" }),
                ));
            }
            "nm"
        }
        NetworkConfigBackend::Netplan => {
            let target_path = target.as_deref().unwrap_or_default();
            let target_arg = shell_quote(target_path);
            let interface_arg = shell_quote(&interface);
            apply.push_str(&format!(
                "command -v netplan >/dev/null 2>&1 || fail \"NETWORK_BACKEND_MISSING: 未找到 netplan\"\n\
                 [ -d /etc/netplan ] || fail \"NETWORK_BACKEND_UNAVAILABLE: /etc/netplan 不存在\"\n\
                 ip link show dev {interface_arg} >/dev/null 2>&1 || fail \"NETWORK_INTERFACE_MISSING: 网络接口不存在\"\n\
                 if grep -R -l -E \"^[[:space:]]+{interface}:\" /etc/netplan --include='*.yaml' --include='*.yml' 2>/dev/null | grep -Fvx {target_arg} | grep -q .; then\n  \
                   fail \"NETWORK_CONFIG_CONFLICT: 接口已由其他 netplan 配置管理；请先手动迁移以避免覆盖\"\n\
                 fi\n\
                 if [ -e {target_arg} ] || [ -L {target_arg} ]; then\n  \
                   [ -f {target_arg} ] && [ ! -L {target_arg} ] || fail \"NETWORK_CONFIG_UNSAFE: 目标配置不是普通文件\"\n  \
                   cp -p {target_arg} \"$BACKUP_DIR/target\"\n  \
                   : > \"$BACKUP_DIR/target.present\"\n\
                 fi\n\
                 TMP_TARGET=$(mktemp /etc/netplan/.orbitdesk-network.XXXXXX) || fail \"NETWORK_TEMP_FAILED: 无法创建临时配置\"\n\
                 chmod 0644 \"$TMP_TARGET\"\n"
            ));
            rollback.push_str(&format!(
                "TARGET={target_arg}\nIFACE={interface_arg}\n\
                 if [ -f \"$BACKUP_DIR/target\" ]; then cp -p \"$BACKUP_DIR/target\" \"$TARGET\"; else rm -f \"$TARGET\"; fi\n\
                 netplan generate >/dev/null 2>&1 || true\n\
                 netplan apply >/dev/null 2>&1 || true\n"
            ));
            apply.push_str("cat > \"$TMP_TARGET\" <<'ORBITDESK_NETPLAN'\n");
            apply.push_str("network:\n  version: 2\n  ethernets:\n");
            apply.push_str(&format!("    {interface}:\n"));
            if dhcp {
                apply.push_str("      dhcp4: true\n");
            } else {
                apply.push_str("      dhcp4: false\n      dhcp6: false\n      addresses:\n");
                for address in &addresses {
                    apply.push_str(&format!("        - {address}\n"));
                }
                if let Some(gateway) = &gateway {
                    apply.push_str(&format!(
                        "      routes:\n        - to: default\n          via: {gateway}\n"
                    ));
                }
                if !dns_servers.is_empty() {
                    apply.push_str("      nameservers:\n        addresses:\n");
                    for server in &dns_servers {
                        apply.push_str(&format!("          - {server}\n"));
                    }
                }
            }
            apply.push_str(
                "ORBITDESK_NETPLAN\nmv -f \"$TMP_TARGET\" \"$TARGET\"\n\
                 netplan generate\nnetplan apply\n",
            );
            "netplan"
        }
        NetworkConfigBackend::SystemdNetworkd => {
            let target_path = target.as_deref().unwrap_or_default();
            let target_arg = shell_quote(target_path);
            let target_comment = shell_quote(&format!("# {target_path}"));
            let interface_arg = shell_quote(&interface);
            apply.push_str(&format!(
                "command -v networkctl >/dev/null 2>&1 || fail \"NETWORK_BACKEND_MISSING: 未找到 networkctl\"\n\
                 [ -d /etc/systemd/network ] || fail \"NETWORK_BACKEND_UNAVAILABLE: /etc/systemd/network 不存在\"\n\
                 ip link show dev {interface_arg} >/dev/null 2>&1 || fail \"NETWORK_INTERFACE_MISSING: 网络接口不存在\"\n\
                 if networkctl cat {interface_arg} 2>/dev/null | grep -E '^# /etc/systemd/network/' | grep -Fvx {target_comment} | grep -q .; then\n  \
                   fail \"NETWORK_CONFIG_CONFLICT: 接口已由其他 systemd-networkd 配置匹配；请先手动迁移以避免覆盖\"\n\
                 fi\n\
                 if grep -R -l -E \"^[[:space:]]*Name={interface}([[:space:]]|$)\" /etc/systemd/network --include='*.network' 2>/dev/null | grep -Fvx {target_arg} | grep -q .; then\n  \
                   fail \"NETWORK_CONFIG_CONFLICT: 接口已由其他 systemd-networkd 配置管理；请先手动迁移以避免覆盖\"\n\
                 fi\n\
                 if [ -e {target_arg} ] || [ -L {target_arg} ]; then\n  \
                   [ -f {target_arg} ] && [ ! -L {target_arg} ] || fail \"NETWORK_CONFIG_UNSAFE: 目标配置不是普通文件\"\n  \
                   cp -p {target_arg} \"$BACKUP_DIR/target\"\n  \
                   : > \"$BACKUP_DIR/target.present\"\n\
                 fi\n\
                 TMP_TARGET=$(mktemp /etc/systemd/network/.orbitdesk-network.XXXXXX) || fail \"NETWORK_TEMP_FAILED: 无法创建临时配置\"\n\
                 chmod 0644 \"$TMP_TARGET\"\n"
            ));
            rollback.push_str(&format!(
                "TARGET={target_arg}\nIFACE={interface_arg}\n\
                 if [ -f \"$BACKUP_DIR/target\" ]; then cp -p \"$BACKUP_DIR/target\" \"$TARGET\"; else rm -f \"$TARGET\"; fi\n\
                 networkctl reload >/dev/null 2>&1 || true\n\
                 networkctl reconfigure \"$IFACE\" >/dev/null 2>&1 || true\n"
            ));
            apply.push_str("cat > \"$TMP_TARGET\" <<'ORBITDESK_NETWORKD'\n");
            apply.push_str(&format!("[Match]\nName={interface}\n[Network]\n"));
            if dhcp {
                apply.push_str("DHCP=yes\n");
            } else {
                for address in &addresses {
                    apply.push_str(&format!("Address={address}\n"));
                }
                if let Some(gateway) = &gateway {
                    apply.push_str(&format!("Gateway={gateway}\n"));
                }
                for server in &dns_servers {
                    apply.push_str(&format!("DNS={server}\n"));
                }
            }
            apply.push_str(
                "ORBITDESK_NETWORKD\nmv -f \"$TMP_TARGET\" \"$TARGET\"\n\
                 networkctl reload\nnetworkctl reconfigure \"$IFACE\"\n",
            );
            "networkd"
        }
    };

    let mut script = String::new();
    writeln!(script, "set -eu").expect("write script");
    writeln!(script, "umask 077").expect("write script");
    writeln!(script, "if [ \"$(id -u)\" -ne 0 ]; then").expect("write script");
    writeln!(
        script,
        "  echo 'NETWORK_ROOT_REQUIRED: 应用网络配置需要 root 权限；当前 SSH 用户权限不足' >&2"
    )
    .expect("write script");
    writeln!(script, "  exit 77").expect("write script");
    writeln!(script, "fi").expect("write script");
    writeln!(
        script,
        "BACKUP_DIR=$(mktemp -d /run/orbitdesk-network.XXXXXX 2>/dev/null || mktemp -d /tmp/orbitdesk-network.XXXXXX) || exit 78"
    )
    .expect("write script");
    writeln!(script, "chmod 0700 \"$BACKUP_DIR\"").expect("write script");
    writeln!(script, "ACTIVE=\"$BACKUP_DIR/active\"").expect("write script");
    writeln!(script, "ROLLBACK_SCRIPT=\"$BACKUP_DIR/rollback.sh\"").expect("write script");
    writeln!(script, ": > \"$ACTIVE\"").expect("write script");
    writeln!(script, "TMP_TARGET=''").expect("write script");
    writeln!(script, "WATCHDOG_PID=''").expect("write script");
    writeln!(script, "fail() {{ echo \"$1\" >&2; exit 1; }}").expect("write script");
    writeln!(script, "cleanup() {{").expect("write script");
    writeln!(script, "  code=$?").expect("write script");
    writeln!(script, "  trap - EXIT HUP INT TERM").expect("write script");
    writeln!(script, "  rm -f \"$ACTIVE\"").expect("write script");
    writeln!(
        script,
        "  if [ -n \"$WATCHDOG_PID\" ]; then kill \"$WATCHDOG_PID\" >/dev/null 2>&1 || true; fi"
    )
    .expect("write script");
    writeln!(
        script,
        "  if [ \"$code\" -ne 0 ] && [ -f \"$ROLLBACK_SCRIPT\" ]; then sh \"$ROLLBACK_SCRIPT\" \"$BACKUP_DIR\" >/dev/null 2>&1 || true; fi"
    )
    .expect("write script");
    writeln!(
        script,
        "  if [ -n \"$TMP_TARGET\" ]; then rm -f \"$TMP_TARGET\"; fi"
    )
    .expect("write script");
    writeln!(script, "  rm -rf \"$BACKUP_DIR\"").expect("write script");
    writeln!(script, "  exit \"$code\"").expect("write script");
    writeln!(script, "}}").expect("write script");
    writeln!(script, "trap cleanup EXIT").expect("write script");
    writeln!(script, "trap 'exit 129' HUP").expect("write script");
    writeln!(script, "trap 'exit 130' INT").expect("write script");
    writeln!(script, "trap 'exit 143' TERM").expect("write script");
    writeln!(script, "cat > \"$ROLLBACK_SCRIPT\" <<'ORBITDESK_ROLLBACK'").expect("write script");
    script.push_str(&rollback);
    writeln!(
        script,
        "ORBITDESK_ROLLBACK\nchmod 0700 \"$ROLLBACK_SCRIPT\""
    )
    .expect("write script");
    script.push_str(&apply);
    writeln!(script, "verify_target() {{").expect("write script");
    writeln!(script, "  attempt=0").expect("write script");
    writeln!(script, "  while [ \"$attempt\" -lt 20 ]; do").expect("write script");
    writeln!(
        script,
        "    if ip -o link show dev {interface_arg} 2>/dev/null | grep -Eq 'state UP|LOWER_UP'; then",
        interface_arg = shell_quote(&interface)
    )
    .expect("write script");
    if dhcp {
        writeln!(
            script,
            "      if ip -o addr show dev {interface_arg} scope global 2>/dev/null | grep -q ' inet'; then return 0; fi",
            interface_arg = shell_quote(&interface)
        )
        .expect("write script");
    } else {
        writeln!(script, "      ok=1").expect("write script");
        writeln!(
            script,
            "      observed=$(ip -o addr show dev {interface_arg} scope global 2>/dev/null | awk '{{print $4}}')",
            interface_arg = shell_quote(&interface)
        )
        .expect("write script");
        for address in &addresses {
            writeln!(
                script,
                "      printf '%s\\n' \"$observed\" | grep -Fqx {address} || ok=0",
                address = shell_quote(address)
            )
            .expect("write script");
        }
        if let Some(gateway) = &gateway {
            writeln!(
                script,
                "      ip route show default 2>/dev/null | grep -Fq {prefix} || ok=0",
                prefix = shell_quote(&format!("via {gateway} "))
            )
            .expect("write script");
        }
        writeln!(script, "      if [ \"$ok\" -eq 1 ]; then return 0; fi").expect("write script");
    }
    writeln!(script, "    fi").expect("write script");
    writeln!(script, "    attempt=$((attempt + 1))").expect("write script");
    writeln!(script, "    sleep 1").expect("write script");
    writeln!(script, "  done").expect("write script");
    writeln!(script, "  return 1").expect("write script");
    writeln!(script, "}}").expect("write script");
    writeln!(
        script,
        "nohup sh -c 'sleep 90 & child=$!; trap \"kill \\\"$child\\\" 2>/dev/null || true; exit 0\" TERM INT; wait \"$child\" || exit 0; if [ -f \"$1/active\" ]; then sh \"$1/rollback.sh\" \"$1\" >/dev/null 2>&1 || true; fi' sh \"$BACKUP_DIR\" >/dev/null 2>&1 &"
    )
    .expect("write script");
    writeln!(script, "WATCHDOG_PID=$!").expect("write script");
    writeln!(
        script,
        "verify_target || fail \"NETWORK_VERIFY_FAILED: 配置已写入但接口验证失败，已执行自动回滚\""
    )
    .expect("write script");
    writeln!(script, "trap - EXIT HUP INT TERM").expect("write script");
    writeln!(script, "rm -f \"$ACTIVE\"").expect("write script");
    writeln!(script, "kill \"$WATCHDOG_PID\" >/dev/null 2>&1 || true").expect("write script");
    writeln!(script, "wait \"$WATCHDOG_PID\" >/dev/null 2>&1 || true").expect("write script");
    writeln!(script, "rm -rf \"$BACKUP_DIR\"").expect("write script");
    writeln!(
        script,
        "printf 'Network configuration applied: backend=%s interface=%s rollback=disarmed\\n' {backend} {interface}",
        backend = shell_quote(backend_kind),
        interface = shell_quote(&interface)
    )
    .expect("write script");
    Ok(script)
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

impl SystemInventory {
    pub fn memory_used(&self) -> Option<u64> {
        let total = self.memory_total?;
        let available = self.memory_available?;
        Some(total.saturating_sub(available))
    }

    pub fn swap_used(&self) -> Option<u64> {
        let total = self.swap_total?;
        let free = self.swap_free?;
        Some(total.saturating_sub(free))
    }
}

const SYSTEM_MONITOR_DIRECTORY: &str = "system-monitor";
const SYSTEM_MONITOR_FILE_NAME: &str = "history.json";
const SYSTEM_MONITOR_SCHEMA_VERSION: u32 = 1;
const SYSTEM_MONITOR_MAX_HOSTS: usize = 64;
const SYSTEM_MONITOR_MAX_SAMPLES: usize = 360;
const SYSTEM_MONITOR_MAX_FILE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SystemMonitorDocument {
    schema_version: u32,
    #[serde(default)]
    thresholds: SystemAlertThresholds,
    #[serde(default)]
    hosts: BTreeMap<String, SystemMonitorHostState>,
}

impl Default for SystemMonitorDocument {
    fn default() -> Self {
        Self {
            schema_version: SYSTEM_MONITOR_SCHEMA_VERSION,
            thresholds: SystemAlertThresholds::default(),
            hosts: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SystemMonitorHostState {
    hostname: String,
    last_seen_unix: u64,
    samples: Vec<SystemMetricSample>,
}

impl NativeRuntime {
    pub fn system_monitor_record_blocking(
        &self,
        node_id: &str,
        inventory: &SystemInventory,
    ) -> Result<SystemMonitorSnapshot, RuntimeError> {
        let node_id = normalized_node_id(node_id)?;
        self.require_open_monitor()?;
        let path = self.system_monitor_path();
        let mut document = load_system_monitor_document(&path)?;
        let now = inventory
            .captured_at_unix
            .filter(|value| *value > 0)
            .unwrap_or_else(now_unix_seconds);
        let hostname = if inventory.hostname.trim().is_empty() {
            node_id.clone()
        } else {
            inventory.hostname.trim().chars().take(255).collect()
        };
        let previous_sample = document
            .hosts
            .get(&node_id)
            .and_then(|state| state.samples.last());
        let sample = build_system_metric_sample(inventory, previous_sample, now);
        let state =
            document
                .hosts
                .entry(node_id.clone())
                .or_insert_with(|| SystemMonitorHostState {
                    hostname: hostname.clone(),
                    last_seen_unix: sample.captured_at_unix,
                    samples: Vec::new(),
                });
        state.hostname = hostname;
        state.last_seen_unix = sample.captured_at_unix;
        if state
            .samples
            .last()
            .is_some_and(|last| last.captured_at_unix == sample.captured_at_unix)
        {
            if let Some(last) = state.samples.last_mut() {
                *last = sample;
            }
        } else {
            state.samples.push(sample);
        }
        if state.samples.len() > SYSTEM_MONITOR_MAX_SAMPLES {
            let excess = state.samples.len() - SYSTEM_MONITOR_MAX_SAMPLES;
            state.samples.drain(..excess);
        }
        while document.hosts.len() > SYSTEM_MONITOR_MAX_HOSTS {
            let Some(oldest) = document
                .hosts
                .iter()
                .filter(|(key, _)| key.as_str() != node_id)
                .min_by_key(|(_, state)| state.last_seen_unix)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            document.hosts.remove(&oldest);
        }
        write_system_monitor_document(&path, &document)?;
        Ok(system_monitor_snapshot_from_state(
            &node_id,
            document.hosts.get(&node_id).expect("recorded host exists"),
            document.thresholds,
        ))
    }

    pub fn system_monitor_snapshot_blocking(
        &self,
        node_id: &str,
    ) -> Result<SystemMonitorSnapshot, RuntimeError> {
        let node_id = normalized_node_id(node_id)?;
        self.require_open_monitor()?;
        let document = load_system_monitor_document(&self.system_monitor_path())?;
        Ok(match document.hosts.get(&node_id) {
            Some(state) => system_monitor_snapshot_from_state(&node_id, state, document.thresholds),
            None => SystemMonitorSnapshot {
                node_id,
                thresholds: document.thresholds,
                ..SystemMonitorSnapshot::default()
            },
        })
    }

    pub fn system_monitor_overview_blocking(&self) -> Result<SystemMonitorOverview, RuntimeError> {
        self.require_open_monitor()?;
        let document = load_system_monitor_document(&self.system_monitor_path())?;
        let mut hosts = document
            .hosts
            .iter()
            .filter_map(|(node_id, state)| {
                let latest = state.samples.last().cloned()?;
                Some(SystemHostMonitorSummary {
                    node_id: node_id.clone(),
                    hostname: state.hostname.clone(),
                    sampled_at_unix: state.last_seen_unix,
                    sample_count: state.samples.len(),
                    alerts: evaluate_system_alerts(&latest, document.thresholds),
                    latest,
                })
            })
            .collect::<Vec<_>>();
        hosts.sort_by(|left, right| {
            right
                .sampled_at_unix
                .cmp(&left.sampled_at_unix)
                .then_with(|| left.hostname.cmp(&right.hostname))
        });
        let active_alert_count = hosts.iter().map(|host| host.alerts.len()).sum();
        Ok(SystemMonitorOverview {
            generated_at_unix: now_unix_seconds(),
            hosts,
            active_alert_count,
        })
    }

    pub fn system_monitor_clear_blocking(&self, node_id: Option<&str>) -> Result<(), RuntimeError> {
        self.require_open_monitor()?;
        let path = self.system_monitor_path();
        let mut document = load_system_monitor_document(&path)?;
        match node_id {
            Some(node_id) => {
                let node_id = normalized_node_id(node_id)?;
                document.hosts.remove(&node_id);
            }
            None => document.hosts.clear(),
        }
        write_system_monitor_document(&path, &document)
    }

    pub fn system_alert_thresholds_blocking(&self) -> Result<SystemAlertThresholds, RuntimeError> {
        self.require_open_monitor()?;
        Ok(load_system_monitor_document(&self.system_monitor_path())?.thresholds)
    }

    pub fn set_system_alert_thresholds_blocking(
        &self,
        thresholds: SystemAlertThresholds,
    ) -> Result<(), RuntimeError> {
        self.require_open_monitor()?;
        validate_system_alert_thresholds(thresholds)?;
        let path = self.system_monitor_path();
        let mut document = load_system_monitor_document(&path)?;
        document.thresholds = thresholds;
        write_system_monitor_document(&path, &document)
    }

    fn system_monitor_path(&self) -> PathBuf {
        self.paths()
            .data_dir
            .join(SYSTEM_MONITOR_DIRECTORY)
            .join(SYSTEM_MONITOR_FILE_NAME)
    }

    fn require_open_monitor(&self) -> Result<(), RuntimeError> {
        if self.status()?.is_open() {
            Ok(())
        } else {
            Err(RuntimeError::Locked)
        }
    }
}

fn normalized_node_id(node_id: &str) -> Result<String, RuntimeError> {
    Ok(MachineId::parse(node_id)?.as_str().to_owned())
}

fn validate_system_alert_thresholds(thresholds: SystemAlertThresholds) -> Result<(), RuntimeError> {
    if [
        thresholds.cpu_percent,
        thresholds.memory_percent,
        thresholds.disk_percent,
    ]
    .into_iter()
    .all(|value| (1..=99).contains(&value))
    {
        Ok(())
    } else {
        Err(RuntimeError::InvalidArgument(
            "系统告警阈值必须位于 1% 到 99%".to_owned(),
        ))
    }
}

fn build_system_metric_sample(
    inventory: &SystemInventory,
    previous: Option<&SystemMetricSample>,
    timestamp: u64,
) -> SystemMetricSample {
    let captured_at_unix = previous
        .map(|previous| timestamp.max(previous.captured_at_unix.saturating_add(1)))
        .unwrap_or(timestamp);
    let memory_used = inventory.memory_used();
    let memory_percent = usage_percent_u64(memory_used, inventory.memory_total);
    let disk_percent = usage_percent_u64(inventory.disk_used, inventory.disk_total);
    let cpu_usage_percent = inventory
        .cpu_total_ticks
        .zip(inventory.cpu_idle_ticks)
        .and_then(|(total, idle)| {
            let previous = previous?;
            let previous_total = previous.cpu_total_ticks?;
            let previous_idle = previous.cpu_idle_ticks?;
            let total_delta = total.checked_sub(previous_total)?;
            if total_delta == 0 {
                return None;
            }
            let idle_delta = idle.saturating_sub(previous_idle).min(total_delta);
            let busy = total_delta.saturating_sub(idle_delta);
            Some(((busy.saturating_mul(100) + total_delta / 2) / total_delta).min(100) as u8)
        })
        .or_else(|| {
            let load = inventory.load_average?.0;
            let cores = inventory.cpu_cores?;
            if cores == 0 || !load.is_finite() || load < 0.0 {
                return None;
            }
            Some((load / cores as f32 * 100.0).round().clamp(0.0, 100.0) as u8)
        });
    let elapsed = previous
        .and_then(|previous| captured_at_unix.checked_sub(previous.captured_at_unix))
        .filter(|seconds| *seconds > 0);
    let network_rx_rate =
        previous
            .zip(inventory.network_rx_bytes)
            .and_then(|(previous, current)| {
                let elapsed = elapsed? as f64;
                let delta = current.checked_sub(previous.network_rx_bytes?)?;
                Some((delta as f64 / elapsed).round() as u64)
            });
    let network_tx_rate =
        previous
            .zip(inventory.network_tx_bytes)
            .and_then(|(previous, current)| {
                let elapsed = elapsed? as f64;
                let delta = current.checked_sub(previous.network_tx_bytes?)?;
                Some((delta as f64 / elapsed).round() as u64)
            });
    SystemMetricSample {
        captured_at_unix,
        cpu_load_1m: inventory.load_average.map(|values| values.0),
        cpu_usage_percent,
        memory_used,
        memory_total: inventory.memory_total,
        memory_percent,
        disk_used: inventory.disk_used,
        disk_total: inventory.disk_total,
        disk_percent,
        network_rx_bytes: inventory.network_rx_bytes,
        network_tx_bytes: inventory.network_tx_bytes,
        network_rx_rate,
        network_tx_rate,
        cpu_total_ticks: inventory.cpu_total_ticks,
        cpu_idle_ticks: inventory.cpu_idle_ticks,
    }
}

fn usage_percent_u64(used: Option<u64>, total: Option<u64>) -> Option<u8> {
    let used = used?;
    let total = total?;
    if total == 0 {
        return None;
    }
    Some(
        ((used.min(total) as f64 / total as f64) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u8,
    )
}

fn evaluate_system_alerts(
    sample: &SystemMetricSample,
    thresholds: SystemAlertThresholds,
) -> Vec<SystemAlert> {
    let mut alerts = Vec::new();
    let checks = [
        (
            SystemAlertKind::Cpu,
            "CPU",
            sample.cpu_usage_percent,
            thresholds.cpu_percent,
        ),
        (
            SystemAlertKind::Memory,
            "内存",
            sample.memory_percent,
            thresholds.memory_percent,
        ),
        (
            SystemAlertKind::Disk,
            "系统盘",
            sample.disk_percent,
            thresholds.disk_percent,
        ),
    ];
    for (kind, label, metric, threshold) in checks {
        let Some(metric) = metric else {
            continue;
        };
        if metric < threshold {
            continue;
        }
        let critical_at = threshold.saturating_add(10).min(100);
        let level = if metric >= critical_at {
            SystemAlertLevel::Critical
        } else {
            SystemAlertLevel::Warning
        };
        let severity = match level {
            SystemAlertLevel::Warning => "告警",
            SystemAlertLevel::Critical => "严重",
        };
        alerts.push(SystemAlert {
            kind,
            level,
            metric_percent: metric,
            threshold_percent: threshold,
            message: format!("{label} {metric}% 已触发{severity}阈值（{threshold}%）"),
        });
    }
    alerts
}

fn system_monitor_snapshot_from_state(
    node_id: &str,
    state: &SystemMonitorHostState,
    thresholds: SystemAlertThresholds,
) -> SystemMonitorSnapshot {
    let alerts = state
        .samples
        .last()
        .map(|sample| evaluate_system_alerts(sample, thresholds))
        .unwrap_or_default();
    SystemMonitorSnapshot {
        node_id: node_id.to_owned(),
        hostname: state.hostname.clone(),
        sampled_at_unix: state.samples.last().map(|sample| sample.captured_at_unix),
        samples: state.samples.clone(),
        alerts,
        thresholds,
    }
}

fn ensure_system_monitor_directory(path: &Path) -> Result<(), RuntimeError> {
    fs::create_dir_all(path).map_err(|error| RuntimeError::io("创建监控历史目录", path, error))?;
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| RuntimeError::io("检查监控历史目录", path, error))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(RuntimeError::invalid_path(path, "监控历史目录不是普通目录"));
    }
    orbit_storage::restrict_private_path(path, true)
        .map_err(|error| RuntimeError::io("限制监控历史目录权限", path, error))
}

fn load_system_monitor_document(path: &Path) -> Result<SystemMonitorDocument, RuntimeError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(SystemMonitorDocument::default());
        }
        Err(error) => return Err(RuntimeError::io("检查监控历史文件", path, error)),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(RuntimeError::invalid_path(path, "监控历史文件不是普通文件"));
    }
    if metadata.len() > SYSTEM_MONITOR_MAX_FILE_BYTES as u64 {
        return Err(RuntimeError::InvalidArgument(
            "系统监控历史文件超过安全上限".to_owned(),
        ));
    }
    let bytes =
        fs::read(path).map_err(|error| RuntimeError::io("读取监控历史文件", path, error))?;
    let mut document: SystemMonitorDocument = serde_json::from_slice(&bytes)
        .map_err(|_| RuntimeError::InvalidArgument("系统监控历史文件损坏".to_owned()))?;
    if document.schema_version != SYSTEM_MONITOR_SCHEMA_VERSION {
        return Err(RuntimeError::InvalidArgument(
            "系统监控历史文件版本不受支持".to_owned(),
        ));
    }
    validate_system_alert_thresholds(document.thresholds)?;
    document.hosts.retain(|key, state| {
        valid_monitor_node_key(key)
            && !state.hostname.chars().any(char::is_control)
            && !state.samples.is_empty()
    });
    for state in document.hosts.values_mut() {
        state.hostname = state.hostname.chars().take(255).collect();
        state.samples.sort_by_key(|sample| sample.captured_at_unix);
        state.samples.dedup_by_key(|sample| sample.captured_at_unix);
        if state.samples.len() > SYSTEM_MONITOR_MAX_SAMPLES {
            let excess = state.samples.len() - SYSTEM_MONITOR_MAX_SAMPLES;
            state.samples.drain(..excess);
        }
        state.last_seen_unix = state
            .samples
            .last()
            .map(|sample| sample.captured_at_unix)
            .unwrap_or_default();
    }
    while document.hosts.len() > SYSTEM_MONITOR_MAX_HOSTS {
        let Some(oldest) = document
            .hosts
            .iter()
            .min_by_key(|(_, state)| state.last_seen_unix)
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        document.hosts.remove(&oldest);
    }
    Ok(document)
}

fn valid_monitor_node_key(value: &str) -> bool {
    MachineId::parse(value).is_ok()
}

fn write_system_monitor_document(
    path: &Path,
    document: &SystemMonitorDocument,
) -> Result<(), RuntimeError> {
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    ensure_system_monitor_directory(directory)?;
    let encoded = serde_json::to_vec(document)
        .map_err(|error| RuntimeError::Internal(format!("序列化监控历史失败: {error}")))?;
    if encoded.len() > SYSTEM_MONITOR_MAX_FILE_BYTES {
        return Err(RuntimeError::InvalidArgument(
            "系统监控历史超过安全上限，请清理历史后重试".to_owned(),
        ));
    }
    let temporary = directory.join(format!(
        ".{SYSTEM_MONITOR_FILE_NAME}.{}.tmp",
        temporary_monitor_stamp()
    ));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let result = (|| -> Result<(), RuntimeError> {
        let mut file = options
            .open(&temporary)
            .map_err(|error| RuntimeError::io("创建监控历史临时文件", &temporary, error))?;
        orbit_storage::restrict_private_path(&temporary, false)
            .map_err(|error| RuntimeError::io("限制监控历史临时文件权限", &temporary, error))?;
        file.write_all(&encoded)
            .map_err(|error| RuntimeError::io("写入监控历史临时文件", &temporary, error))?;
        file.sync_all()
            .map_err(|error| RuntimeError::io("同步监控历史临时文件", &temporary, error))?;
        drop(file);
        commit_monitor_file(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(unix)]
fn commit_monitor_file(temporary: &Path, destination: &Path) -> Result<(), RuntimeError> {
    fs::rename(temporary, destination)
        .map_err(|error| RuntimeError::io("提交监控历史文件", destination, error))
}

#[cfg(not(unix))]
fn commit_monitor_file(temporary: &Path, destination: &Path) -> Result<(), RuntimeError> {
    let backup = destination.with_extension("json.bak");
    if backup.exists() {
        fs::remove_file(&backup)
            .map_err(|error| RuntimeError::io("清理监控历史备份", &backup, error))?;
    }
    if destination.exists() {
        fs::rename(destination, &backup)
            .map_err(|error| RuntimeError::io("备份监控历史文件", destination, error))?;
    }
    match fs::rename(temporary, destination) {
        Ok(()) => {
            let _ = fs::remove_file(&backup);
            Ok(())
        }
        Err(error) => {
            if backup.exists() {
                let _ = fs::rename(&backup, destination);
            }
            Err(RuntimeError::io("提交监控历史文件", destination, error))
        }
    }
}

fn temporary_monitor_stamp() -> String {
    format!(
        "{}-{}-{}",
        now_unix_seconds(),
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.subsec_nanos())
            .unwrap_or_default()
    )
}

fn now_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

const SYSTEM_COMPOSE_DIRECTORY: &str = "system-compose";
const COMPOSE_SNAPSHOT_SCHEMA_VERSION: u32 = 1;
const MAX_COMPOSE_CONFIG_FILES: usize = 8;
const MAX_COMPOSE_CONFIG_FILE_BYTES: u64 = 256 * 1024;
const MAX_COMPOSE_CONFIG_TOTAL_BYTES: usize = 1024 * 1024;
const MAX_COMPOSE_SERVICES: usize = 128;
const MAX_COMPOSE_SNAPSHOTS_PER_PROJECT: usize = 12;
const MAX_COMPOSE_SNAPSHOT_FILE_BYTES: usize = 6 * 1024 * 1024;
const MAX_COMPOSE_SNAPSHOT_ID_BYTES: usize = 80;
const MAX_COMPOSE_SNAPSHOT_SCAN_FILES: usize = 64;

static COMPOSE_SNAPSHOT_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredComposeConfigFile {
    path: String,
    size: usize,
    sha256: String,
    content_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredComposeSnapshot {
    schema_version: u32,
    summary: ComposeSnapshotSummary,
    files: Vec<StoredComposeConfigFile>,
}

impl StoredComposeSnapshot {
    fn file_contents(&self) -> Result<Vec<Vec<u8>>, RuntimeError> {
        self.files
            .iter()
            .map(|file| {
                let bytes = hex_decode(&file.content_hex)?;
                if bytes.len() != file.size || sha256_hex(&bytes) != file.sha256 {
                    return Err(RuntimeError::InvalidArgument(
                        "Compose 快照文件内容校验失败".to_owned(),
                    ));
                }
                Ok(bytes)
            })
            .collect()
    }
}

impl NativeRuntime {
    pub fn system_compose_snapshots_blocking(
        &self,
        machine_id: &str,
        project: &str,
    ) -> Result<Vec<ComposeSnapshotSummary>, RuntimeError> {
        self.require_open_monitor()?;
        let machine_id = normalized_node_id(machine_id)?;
        validate_compose_project(project)?;
        list_compose_snapshots(&self.paths().data_dir, &machine_id, project)
    }

    pub fn system_compose_delete_snapshot_blocking(
        &self,
        machine_id: &str,
        project: &str,
        snapshot_id: &str,
    ) -> Result<bool, RuntimeError> {
        self.require_open_monitor()?;
        let machine_id = normalized_node_id(machine_id)?;
        validate_compose_project(project)?;
        validate_compose_snapshot_id(snapshot_id)?;
        let directory = compose_snapshot_directory(&self.paths().data_dir, &machine_id, project);
        let path = directory.join(format!("{snapshot_id}.json"));
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_file() {
                    return Err(RuntimeError::invalid_path(&path, "快照不是普通文件"));
                }
                fs::remove_file(&path)
                    .map_err(|error| RuntimeError::io("删除 Compose 快照", &path, error))?;
                Ok(true)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(RuntimeError::io("检查 Compose 快照", &path, error)),
        }
    }
}

fn validate_compose_snapshot_id(snapshot_id: &str) -> Result<(), RuntimeError> {
    let valid = (4..=MAX_COMPOSE_SNAPSHOT_ID_BYTES).contains(&snapshot_id.len())
        && snapshot_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    if !valid {
        return Err(RuntimeError::InvalidArgument(
            "Compose 快照标识无效".to_owned(),
        ));
    }
    Ok(())
}

fn next_compose_snapshot_id(captured_at_unix: u64) -> String {
    let sequence = COMPOSE_SNAPSHOT_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("snap-{captured_at_unix}-{}-{sequence}", std::process::id())
}

fn parse_compose_config_files(config_files: &str) -> Result<Vec<String>, RuntimeError> {
    let files = config_files
        .split(',')
        .map(str::trim)
        .filter(|file| !file.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if files.is_empty() || files.len() > MAX_COMPOSE_CONFIG_FILES {
        return Err(RuntimeError::InvalidArgument(format!(
            "Compose 配置路径数量必须在 1 到 {MAX_COMPOSE_CONFIG_FILES} 之间"
        )));
    }
    let mut unique = BTreeSet::new();
    for file in &files {
        validate_remote_path(file, "Compose 配置")?;
        if file.len() > 512 || !unique.insert(file.clone()) {
            return Err(RuntimeError::InvalidArgument(
                "Compose 配置路径重复或过长".to_owned(),
            ));
        }
    }
    Ok(files)
}

fn compose_project_key(machine_id: &str, project: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(b"orbitdesk.compose.snapshot.v1\0");
    digest.update(machine_id.as_bytes());
    digest.update(b"\0");
    digest.update(project.as_bytes());
    hex_encode(&digest.finalize())
}

fn compose_snapshot_directory(data_dir: &Path, machine_id: &str, project: &str) -> PathBuf {
    data_dir
        .join(SYSTEM_COMPOSE_DIRECTORY)
        .join(compose_project_key(machine_id, project))
}

fn ensure_compose_snapshot_directory(path: &Path) -> Result<(), RuntimeError> {
    fs::create_dir_all(path)
        .map_err(|error| RuntimeError::io("创建 Compose 快照目录", path, error))?;
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| RuntimeError::io("检查 Compose 快照目录", path, error))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(RuntimeError::invalid_path(
            path,
            "Compose 快照路径不是普通目录",
        ));
    }
    orbit_storage::restrict_private_path(path, true)
        .map_err(|error| RuntimeError::io("限制 Compose 快照目录权限", path, error))
}

fn write_compose_snapshot_preserving(
    data_dir: &Path,
    machine_id: &str,
    project: &str,
    snapshot: &StoredComposeSnapshot,
    preserved_snapshot_ids: &[&str],
) -> Result<(), RuntimeError> {
    validate_compose_snapshot_document(snapshot, machine_id, project, Some(&snapshot.summary.id))?;
    for snapshot_id in preserved_snapshot_ids {
        validate_compose_snapshot_id(snapshot_id)?;
    }
    let directory = compose_snapshot_directory(data_dir, machine_id, project);
    ensure_compose_snapshot_directory(&directory)?;
    let encoded = serde_json::to_vec(snapshot)
        .map_err(|error| RuntimeError::Internal(format!("序列化 Compose 快照失败: {error}")))?;
    if encoded.len() > MAX_COMPOSE_SNAPSHOT_FILE_BYTES {
        return Err(RuntimeError::InvalidArgument(
            "Compose 快照超过安全大小上限".to_owned(),
        ));
    }
    let path = directory.join(format!("{}.json", snapshot.summary.id));
    write_private_system_bytes_atomic(&path, &encoded)?;
    prune_compose_snapshots(
        data_dir,
        machine_id,
        project,
        &snapshot.summary.id,
        preserved_snapshot_ids,
    )?;
    Ok(())
}

fn write_private_system_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), RuntimeError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    ensure_compose_snapshot_directory(parent)?;
    let temporary = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("snapshot"),
        temporary_monitor_stamp()
    ));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let result = (|| -> Result<(), RuntimeError> {
        let mut file = options
            .open(&temporary)
            .map_err(|error| RuntimeError::io("创建快照临时文件", &temporary, error))?;
        orbit_storage::restrict_private_path(&temporary, false)
            .map_err(|error| RuntimeError::io("限制快照临时文件权限", &temporary, error))?;
        file.write_all(bytes)
            .map_err(|error| RuntimeError::io("写入快照临时文件", &temporary, error))?;
        file.sync_all()
            .map_err(|error| RuntimeError::io("同步快照临时文件", &temporary, error))?;
        drop(file);
        commit_monitor_file(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn load_compose_snapshot(
    data_dir: &Path,
    machine_id: &str,
    project: &str,
    snapshot_id: &str,
) -> Result<StoredComposeSnapshot, RuntimeError> {
    validate_compose_project(project)?;
    validate_compose_snapshot_id(snapshot_id)?;
    let directory = compose_snapshot_directory(data_dir, machine_id, project);
    let metadata = fs::symlink_metadata(&directory)
        .map_err(|error| RuntimeError::io("检查 Compose 快照目录", &directory, error))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(RuntimeError::invalid_path(
            &directory,
            "Compose 快照路径不是普通目录",
        ));
    }
    let path = directory.join(format!("{snapshot_id}.json"));
    let metadata = fs::symlink_metadata(&path)
        .map_err(|error| RuntimeError::io("检查 Compose 快照", &path, error))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(RuntimeError::invalid_path(
            &path,
            "Compose 快照不是普通文件",
        ));
    }
    if metadata.len() > MAX_COMPOSE_SNAPSHOT_FILE_BYTES as u64 {
        return Err(RuntimeError::InvalidArgument(
            "Compose 快照文件超过安全大小上限".to_owned(),
        ));
    }
    let bytes =
        fs::read(&path).map_err(|error| RuntimeError::io("读取 Compose 快照", &path, error))?;
    let snapshot: StoredComposeSnapshot = serde_json::from_slice(&bytes)
        .map_err(|_| RuntimeError::InvalidArgument("Compose 快照文件损坏".to_owned()))?;
    validate_compose_snapshot_document(&snapshot, machine_id, project, Some(snapshot_id))?;
    Ok(snapshot)
}

fn list_compose_snapshots(
    data_dir: &Path,
    machine_id: &str,
    project: &str,
) -> Result<Vec<ComposeSnapshotSummary>, RuntimeError> {
    let directory = compose_snapshot_directory(data_dir, machine_id, project);
    let metadata = match fs::symlink_metadata(&directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(RuntimeError::io("检查 Compose 快照目录", &directory, error)),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(RuntimeError::invalid_path(
            &directory,
            "Compose 快照路径不是普通目录",
        ));
    }
    let mut snapshots = Vec::new();
    let entries = fs::read_dir(&directory)
        .map_err(|error| RuntimeError::io("读取 Compose 快照目录", &directory, error))?;
    for entry in entries.take(MAX_COMPOSE_SNAPSHOT_SCAN_FILES) {
        let entry = entry
            .map_err(|error| RuntimeError::io("读取 Compose 快照目录项", &directory, error))?;
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
            continue;
        }
        let Some(snapshot_id) = path.file_stem().and_then(|name| name.to_str()) else {
            continue;
        };
        if validate_compose_snapshot_id(snapshot_id).is_err() {
            continue;
        }
        snapshots.push(load_compose_snapshot(data_dir, machine_id, project, snapshot_id)?.summary);
    }
    snapshots.sort_by(|left, right| {
        right
            .captured_at_unix
            .cmp(&left.captured_at_unix)
            .then_with(|| right.id.cmp(&left.id))
    });
    Ok(snapshots)
}

fn prune_compose_snapshots(
    data_dir: &Path,
    machine_id: &str,
    project: &str,
    keep_id: &str,
    preserved_snapshot_ids: &[&str],
) -> Result<(), RuntimeError> {
    let snapshots = list_compose_snapshots(data_dir, machine_id, project)?;
    let directory = compose_snapshot_directory(data_dir, machine_id, project);
    let existing = snapshots
        .iter()
        .map(|snapshot| snapshot.id.as_str())
        .collect::<BTreeSet<_>>();
    let mut protected = BTreeSet::new();
    protected.insert(keep_id.to_owned());
    for snapshot_id in preserved_snapshot_ids {
        validate_compose_snapshot_id(snapshot_id)?;
        if existing.contains(snapshot_id) {
            protected.insert((*snapshot_id).to_owned());
        }
    }
    if protected.len() > MAX_COMPOSE_SNAPSHOTS_PER_PROJECT {
        return Err(RuntimeError::InvalidArgument(
            "需要保留的 Compose 快照数量超过上限".to_owned(),
        ));
    }
    let protected_existing = protected
        .iter()
        .filter(|snapshot_id| existing.contains(snapshot_id.as_str()))
        .count();
    let mut remaining = MAX_COMPOSE_SNAPSHOTS_PER_PROJECT.saturating_sub(protected_existing);
    for snapshot in snapshots {
        if protected.contains(&snapshot.id) {
            continue;
        }
        if remaining > 0 {
            remaining -= 1;
            continue;
        }
        validate_compose_snapshot_id(&snapshot.id)?;
        let path = directory.join(format!("{}.json", snapshot.id));
        match fs::symlink_metadata(&path) {
            Ok(metadata)
                if metadata.file_type().is_file() && !metadata.file_type().is_symlink() =>
            {
                fs::remove_file(&path)
                    .map_err(|error| RuntimeError::io("清理旧 Compose 快照", &path, error))?;
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(RuntimeError::io("检查旧 Compose 快照", &path, error)),
        }
    }
    Ok(())
}

fn validate_compose_snapshot_document(
    snapshot: &StoredComposeSnapshot,
    machine_id: &str,
    project: &str,
    expected_id: Option<&str>,
) -> Result<(), RuntimeError> {
    if snapshot.schema_version != COMPOSE_SNAPSHOT_SCHEMA_VERSION {
        return Err(RuntimeError::InvalidArgument(
            "Compose 快照版本不受支持".to_owned(),
        ));
    }
    let summary = &snapshot.summary;
    validate_compose_snapshot_id(&summary.id)?;
    if expected_id.is_some_and(|expected| expected != summary.id)
        || summary.machine_id != machine_id
        || summary.project != project
    {
        return Err(RuntimeError::InvalidArgument(
            "Compose 快照归属校验失败".to_owned(),
        ));
    }
    validate_compose_project(&summary.project)?;
    if summary.services.len() > MAX_COMPOSE_SERVICES
        || summary.config_files.is_empty()
        || summary.config_files.len() > MAX_COMPOSE_CONFIG_FILES
        || snapshot.files.len() != summary.config_files.len()
        || summary.total_config_bytes > MAX_COMPOSE_CONFIG_TOTAL_BYTES
        || summary.project_status.len() > 128
        || summary.project_status.chars().any(char::is_control)
    {
        return Err(RuntimeError::InvalidArgument(
            "Compose 快照元数据无效".to_owned(),
        ));
    }
    let mut total = 0_usize;
    for (summary_file, stored) in summary.config_files.iter().zip(&snapshot.files) {
        validate_remote_path(&summary_file.path, "Compose 快照配置")?;
        if summary_file.path != stored.path
            || summary_file.size != stored.size
            || summary_file.sha256 != stored.sha256
            || stored.content_hex.len() > MAX_COMPOSE_CONFIG_FILE_BYTES as usize * 2
        {
            return Err(RuntimeError::InvalidArgument(
                "Compose 快照文件清单不一致".to_owned(),
            ));
        }
        let decoded = hex_decode(&stored.content_hex)?;
        if decoded.len() != stored.size || sha256_hex(&decoded) != stored.sha256 {
            return Err(RuntimeError::InvalidArgument(
                "Compose 快照文件校验失败".to_owned(),
            ));
        }
        total = total.saturating_add(decoded.len());
        if total > MAX_COMPOSE_CONFIG_TOTAL_BYTES {
            return Err(RuntimeError::InvalidArgument(
                "Compose 快照配置总大小超限".to_owned(),
            ));
        }
    }
    if total != summary.total_config_bytes {
        return Err(RuntimeError::InvalidArgument(
            "Compose 快照大小汇总无效".to_owned(),
        ));
    }
    for service in &summary.services {
        if service.name.is_empty()
            || service.name.len() > 128
            || service.name.chars().any(char::is_control)
            || service.containers.len() > 128
            || service
                .configured_image
                .as_deref()
                .is_some_and(|image| image.len() > 512 || image.chars().any(char::is_control))
        {
            return Err(RuntimeError::InvalidArgument(
                "Compose 快照服务数据无效".to_owned(),
            ));
        }
        for container in &service.containers {
            if container.name.is_empty()
                || container.name.len() > 255
                || container.service != service.name
                || container.image.len() > 512
                || container.status.len() > 512
                || container.name.chars().any(char::is_control)
                || container.image.chars().any(char::is_control)
                || container.status.chars().any(char::is_control)
            {
                return Err(RuntimeError::InvalidArgument(
                    "Compose 快照容器数据无效".to_owned(),
                ));
            }
        }
    }
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex_encode(&Sha256::digest(bytes))
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

fn hex_decode(value: &str) -> Result<Vec<u8>, RuntimeError> {
    if value.len() % 2 != 0 || value.len() > MAX_COMPOSE_CONFIG_TOTAL_BYTES.saturating_mul(2) {
        return Err(RuntimeError::InvalidArgument(
            "Compose 快照十六进制内容无效".to_owned(),
        ));
    }
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let high = hex_nibble(pair[0])?;
        let low = hex_nibble(pair[1])?;
        output.push((high << 4) | low);
    }
    Ok(output)
}

fn hex_nibble(byte: u8) -> Result<u8, RuntimeError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(RuntimeError::InvalidArgument(
            "Compose 快照十六进制内容无效".to_owned(),
        )),
    }
}

fn diff_compose_snapshots(
    base: &StoredComposeSnapshot,
    target: &StoredComposeSnapshot,
    target_snapshot_id: Option<String>,
) -> Result<ComposeSnapshotDiff, RuntimeError> {
    let base_files = base.file_contents()?;
    let target_files = target.file_contents()?;
    let base_by_path = base
        .summary
        .config_files
        .iter()
        .zip(&base_files)
        .map(|(file, content)| (file.path.as_str(), (file, content.as_slice())))
        .collect::<BTreeMap<_, _>>();
    let target_by_path = target
        .summary
        .config_files
        .iter()
        .zip(&target_files)
        .map(|(file, content)| (file.path.as_str(), (file, content.as_slice())))
        .collect::<BTreeMap<_, _>>();
    let paths = base_by_path
        .keys()
        .chain(target_by_path.keys())
        .copied()
        .collect::<BTreeSet<_>>();
    let mut config_changes = Vec::new();
    for path in paths {
        match (base_by_path.get(path), target_by_path.get(path)) {
            (None, Some((_, after))) => config_changes.push(ComposeConfigFileDiff {
                path: path.to_owned(),
                kind: ComposeFileChangeKind::Added,
                added_lines: line_count(after),
                removed_lines: 0,
            }),
            (Some((_, before)), None) => config_changes.push(ComposeConfigFileDiff {
                path: path.to_owned(),
                kind: ComposeFileChangeKind::Removed,
                added_lines: 0,
                removed_lines: line_count(before),
            }),
            (Some((before_meta, before)), Some((after_meta, after)))
                if before_meta.sha256 != after_meta.sha256
                    || before_meta.size != after_meta.size
                    || before != after =>
            {
                let (added_lines, removed_lines) = line_diff_counts(before, after);
                config_changes.push(ComposeConfigFileDiff {
                    path: path.to_owned(),
                    kind: ComposeFileChangeKind::Modified,
                    added_lines,
                    removed_lines,
                });
            }
            _ => {}
        }
    }

    let base_services = base
        .summary
        .services
        .iter()
        .map(|service| (service.name.as_str(), service))
        .collect::<BTreeMap<_, _>>();
    let target_services = target
        .summary
        .services
        .iter()
        .map(|service| (service.name.as_str(), service))
        .collect::<BTreeMap<_, _>>();
    let service_names = base_services
        .keys()
        .chain(target_services.keys())
        .copied()
        .collect::<BTreeSet<_>>();
    let mut services_added = Vec::new();
    let mut services_removed = Vec::new();
    let mut service_changes = Vec::new();
    for name in service_names {
        match (base_services.get(name), target_services.get(name)) {
            (None, Some(_)) => services_added.push(name.to_owned()),
            (Some(_), None) => services_removed.push(name.to_owned()),
            (Some(before), Some(after)) => {
                let images_before = before.container_images();
                let images_after = after.container_images();
                let mut statuses_before = before.container_statuses();
                let mut statuses_after = after.container_statuses();
                statuses_before.sort();
                statuses_before.dedup();
                statuses_after.sort();
                statuses_after.dedup();
                if before.configured_image != after.configured_image
                    || images_before != images_after
                    || statuses_before != statuses_after
                    || before.running() != after.running()
                {
                    service_changes.push(ComposeServiceDiff {
                        service: name.to_owned(),
                        configured_image_before: before.configured_image.clone(),
                        configured_image_after: after.configured_image.clone(),
                        images_before,
                        images_after,
                        statuses_before,
                        statuses_after,
                        running_before: before.running(),
                        running_after: after.running(),
                    });
                }
            }
            (None, None) => {}
        }
    }
    Ok(ComposeSnapshotDiff {
        project: base.summary.project.clone(),
        base_snapshot_id: base.summary.id.clone(),
        target_snapshot_id,
        base_captured_at_unix: base.summary.captured_at_unix,
        target_captured_at_unix: target.summary.captured_at_unix,
        config_changes,
        services_added,
        services_removed,
        service_changes,
    })
}

fn line_count(content: &[u8]) -> usize {
    String::from_utf8_lossy(content).lines().count()
}

fn line_diff_counts(before: &[u8], after: &[u8]) -> (usize, usize) {
    let mut counts = BTreeMap::<String, isize>::new();
    for line in String::from_utf8_lossy(before).lines() {
        *counts.entry(line.to_owned()).or_default() -= 1;
    }
    for line in String::from_utf8_lossy(after).lines() {
        *counts.entry(line.to_owned()).or_default() += 1;
    }
    let mut added = 0_usize;
    let mut removed = 0_usize;
    for delta in counts.values() {
        if *delta > 0 {
            added = added.saturating_add(*delta as usize);
        } else if *delta < 0 {
            removed = removed.saturating_add(delta.unsigned_abs());
        }
    }
    (added, removed)
}

fn section_text(stdout: &str, begin: &str, end: &str) -> String {
    let mut output = Vec::new();
    let mut inside = false;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed == begin {
            inside = true;
            continue;
        }
        if trimmed == end {
            inside = false;
            continue;
        }
        if inside {
            output.push(line);
        }
    }
    output.join("\n").trim().to_owned()
}

fn valid_compose_service_name(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

fn compose_command_base(project: &str, files: &[String]) -> Result<String, RuntimeError> {
    validate_compose_project(project)?;
    let mut base = String::from("$COMPOSE");
    for file in files {
        validate_remote_path(file, "Compose 配置")?;
        base.push_str(&format!(" -f {}", shell_quote(file)));
    }
    base.push_str(&format!(" -p {}", shell_quote(project)));
    Ok(base)
}

fn compose_runtime_prefix() -> &'static str {
    "if docker compose version >/dev/null 2>&1; then\n  COMPOSE='docker compose'\nelif command -v docker-compose >/dev/null 2>&1; then\n  COMPOSE='docker-compose'\nelse\n  echo 'COMPOSE_BINARY_MISSING: 未找到 docker compose 或 docker-compose' >&2\n  exit 127\nfi\n"
}

fn build_compose_state_script(project: &str, files: &[String]) -> Result<String, RuntimeError> {
    let base = compose_command_base(project, files)?;
    let mut script = String::from(compose_runtime_prefix());
    script.push_str("printf 'COMPOSE_SERVICES_BEGIN\\n'\n");
    script.push_str(&format!(
        "{base} config --services 2>/dev/null | head -n 128 || true\n"
    ));
    script.push_str("printf 'COMPOSE_SERVICES_END\\n'\n");
    script.push_str("printf 'COMPOSE_JSON_BEGIN\\n'\n");
    script.push_str(&format!(
        "{base} config --format json 2>/dev/null | head -c 2097152 || true\n"
    ));
    script.push_str("\nprintf 'COMPOSE_JSON_END\\n'\n");
    script.push_str("printf 'COMPOSE_PS_BEGIN\\n'\n");
    script.push_str(&format!(
        "docker ps -a --filter {} --format '{{{{.Names}}}}|{{{{.Label \"com.docker.compose.service\"}}}}|{{{{.Image}}}}|{{{{.Status}}}}' 2>/dev/null | head -n 128 || true\n",
        shell_quote(&format!("label=com.docker.compose.project={project}"))
    ));
    script.push_str("printf 'COMPOSE_PS_END\\n'\n");
    Ok(script)
}

fn parse_compose_config_services(
    json: &str,
) -> Result<BTreeMap<String, Option<String>>, RuntimeError> {
    let trimmed = json.trim();
    if trimmed.is_empty() {
        return Ok(BTreeMap::new());
    }
    let value: serde_json::Value = serde_json::from_str(trimmed)
        .map_err(|_| RuntimeError::InvalidArgument("Compose 配置 JSON 无效".to_owned()))?;
    let Some(services) = value.get("services").and_then(serde_json::Value::as_object) else {
        return Ok(BTreeMap::new());
    };
    if services.len() > MAX_COMPOSE_SERVICES {
        return Err(RuntimeError::InvalidArgument(
            "Compose 服务数量超过安全上限".to_owned(),
        ));
    }
    let mut parsed = BTreeMap::new();
    for (name, service) in services {
        if !valid_compose_service_name(name) {
            return Err(RuntimeError::InvalidArgument(
                "Compose 服务名称无效".to_owned(),
            ));
        }
        let image = service
            .get("image")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|image| !image.is_empty())
            .map(|image| {
                if image.len() > 512 || image.chars().any(char::is_control) {
                    Err(RuntimeError::InvalidArgument(
                        "Compose 服务镜像名称无效".to_owned(),
                    ))
                } else {
                    Ok(image.to_owned())
                }
            })
            .transpose()?;
        parsed.insert(name.clone(), image);
    }
    Ok(parsed)
}

fn parse_compose_state_output(
    stdout: &str,
) -> Result<(String, Vec<ComposeServiceSnapshot>), RuntimeError> {
    let mut services = BTreeMap::<String, ComposeServiceSnapshot>::new();
    for name in section_text(stdout, "COMPOSE_SERVICES_BEGIN", "COMPOSE_SERVICES_END")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(MAX_COMPOSE_SERVICES)
    {
        if !valid_compose_service_name(name) {
            continue;
        }
        services
            .entry(name.to_owned())
            .or_insert_with(|| ComposeServiceSnapshot {
                name: name.to_owned(),
                declared: true,
                configured_image: None,
                containers: Vec::new(),
            });
    }
    let json = section_text(stdout, "COMPOSE_JSON_BEGIN", "COMPOSE_JSON_END");
    if let Ok(configured) = parse_compose_config_services(&json) {
        for (name, image) in configured {
            let service = services
                .entry(name.clone())
                .or_insert_with(|| ComposeServiceSnapshot {
                    name,
                    declared: true,
                    configured_image: None,
                    containers: Vec::new(),
                });
            service.declared = true;
            if image.is_some() {
                service.configured_image = image;
            }
        }
    }
    let mut container_count = 0_usize;
    for line in section_text(stdout, "COMPOSE_PS_BEGIN", "COMPOSE_PS_END")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let mut parts = line.splitn(4, '|');
        let name = parts.next().unwrap_or_default().trim();
        let service = parts.next().unwrap_or_default().trim();
        let image = parts.next().unwrap_or_default().trim();
        let status = parts.next().unwrap_or_default().trim();
        if name.is_empty()
            || name.len() > 255
            || !valid_compose_service_name(service)
            || image.len() > 512
            || status.len() > 512
            || name.chars().any(char::is_control)
            || image.chars().any(char::is_control)
            || status.chars().any(char::is_control)
        {
            continue;
        }
        let lower_status = status.to_ascii_lowercase();
        let running = lower_status.starts_with("up")
            || lower_status.starts_with("running")
            || lower_status.starts_with("restarting");
        let entry = services
            .entry(service.to_owned())
            .or_insert_with(|| ComposeServiceSnapshot {
                name: service.to_owned(),
                declared: false,
                configured_image: None,
                containers: Vec::new(),
            });
        if entry.containers.len() >= 128 {
            continue;
        }
        entry.containers.push(ComposeContainerSnapshot {
            name: name.to_owned(),
            service: service.to_owned(),
            image: image.to_owned(),
            status: status.to_owned(),
            running,
        });
        container_count = container_count.saturating_add(1);
        if container_count >= MAX_COMPOSE_SERVICES * 128 {
            break;
        }
    }
    if services.len() > MAX_COMPOSE_SERVICES {
        return Err(RuntimeError::InvalidArgument(
            "Compose 服务数量超过安全上限".to_owned(),
        ));
    }
    let services = services.into_values().collect::<Vec<_>>();
    let running_count = services
        .iter()
        .flat_map(|service| &service.containers)
        .filter(|container| container.running)
        .count();
    let status = if running_count > 0 {
        format!("running({running_count})")
    } else {
        "stopped".to_owned()
    };
    Ok((status, services))
}

type ComposeContainerStateSignature = (String, String, bool);
type ComposeServiceStateSignature = (bool, Option<String>, Vec<ComposeContainerStateSignature>);
type ComposeRuntimeStateSignature = BTreeMap<String, ComposeServiceStateSignature>;

fn compose_runtime_states_match(
    expected: &[ComposeServiceSnapshot],
    actual: &[ComposeServiceSnapshot],
) -> bool {
    fn signature(services: &[ComposeServiceSnapshot]) -> ComposeRuntimeStateSignature {
        services
            .iter()
            .map(|service| {
                let mut containers = service
                    .containers
                    .iter()
                    .map(|container| {
                        (
                            container.name.clone(),
                            container.image.clone(),
                            container.running,
                        )
                    })
                    .collect::<Vec<_>>();
                containers.sort();
                containers.dedup();
                (
                    service.name.clone(),
                    (
                        service.declared,
                        service.configured_image.clone(),
                        containers,
                    ),
                )
            })
            .collect()
    }
    signature(expected) == signature(actual)
}

fn compose_files_match(expected: &StoredComposeSnapshot, actual: &StoredComposeSnapshot) -> bool {
    expected.summary.config_files.len() == actual.summary.config_files.len()
        && expected
            .summary
            .config_files
            .iter()
            .zip(&actual.summary.config_files)
            .all(|(expected, actual)| {
                expected.path == actual.path
                    && expected.size == actual.size
                    && expected.sha256 == actual.sha256
            })
}

fn build_compose_reconcile_script(
    project: &str,
    files: &[String],
    snapshot: &StoredComposeSnapshot,
) -> Result<String, RuntimeError> {
    let base = compose_command_base(project, files)?;
    let mut script = String::from(compose_runtime_prefix());
    script.push_str(&format!("{base} up -d --remove-orphans\n"));
    let mut stopped = Vec::new();
    let mut missing = Vec::new();
    for service in &snapshot.summary.services {
        if !valid_compose_service_name(&service.name) {
            return Err(RuntimeError::InvalidArgument(
                "Compose 快照包含无效服务名称".to_owned(),
            ));
        }
        if service.declared && service.containers.is_empty() {
            missing.push(shell_quote(&service.name));
        } else if !service.containers.is_empty() && !service.running() {
            stopped.push(shell_quote(&service.name));
        }
    }
    if !stopped.is_empty() {
        script.push_str(&format!("{base} stop {}\n", stopped.join(" ")));
    }
    if !missing.is_empty() {
        script.push_str(&format!("{base} rm --stop --force {}\n", missing.join(" ")));
    }
    Ok(script)
}

fn redacted_compose_output(output: &CommandOutput) -> String {
    let stdout = redact_command_output(&output.stdout);
    let stderr = redact_command_output(&output.stderr);
    if stderr.is_empty() {
        stdout
    } else if stdout.is_empty() {
        stderr
    } else {
        format!("{stderr}\n{stdout}")
    }
    .chars()
    .take(2_000)
    .collect()
}

struct RemoteComposeFile {
    path: String,
    bytes: Vec<u8>,
    stat: SftpFileStat,
}

async fn read_remote_compose_file(
    client: &SftpClient,
    path: &str,
) -> Result<RemoteComposeFile, RuntimeError> {
    validate_remote_path(path, "Compose 配置")?;
    let metadata = client.lstat(path).await?;
    let Some(metadata) = metadata else {
        return Err(RuntimeError::InvalidArgument(format!(
            "Compose 配置文件不存在: {path}"
        )));
    };
    if metadata.is_symlink || metadata.is_dir || !metadata.is_file {
        return Err(RuntimeError::InvalidArgument(format!(
            "Compose 配置必须是普通文件且不能是符号链接: {path}"
        )));
    }
    if metadata.size > MAX_COMPOSE_CONFIG_FILE_BYTES {
        return Err(RuntimeError::InvalidArgument(format!(
            "Compose 配置文件超过 {} KiB 安全上限: {path}",
            MAX_COMPOSE_CONFIG_FILE_BYTES / 1024
        )));
    }
    let (bytes, stat) = client
        .read_file(path, MAX_COMPOSE_CONFIG_FILE_BYTES)
        .await?;
    if bytes.len() as u64 > MAX_COMPOSE_CONFIG_FILE_BYTES {
        return Err(RuntimeError::InvalidArgument(format!(
            "Compose 配置文件超过安全上限: {path}"
        )));
    }
    Ok(RemoteComposeFile {
        path: path.to_owned(),
        bytes,
        stat,
    })
}

async fn read_remote_compose_files(
    client: &SftpClient,
    files: &[String],
) -> Result<Vec<RemoteComposeFile>, RuntimeError> {
    let mut output = Vec::with_capacity(files.len());
    let mut total = 0_usize;
    for path in files {
        let file = read_remote_compose_file(client, path).await?;
        total = total.saturating_add(file.bytes.len());
        if total > MAX_COMPOSE_CONFIG_TOTAL_BYTES {
            return Err(RuntimeError::InvalidArgument(format!(
                "Compose 配置总大小超过 {} KiB 安全上限",
                MAX_COMPOSE_CONFIG_TOTAL_BYTES / 1024
            )));
        }
        output.push(file);
    }
    Ok(output)
}

async fn run_compose_script(
    connection: &SshConnection,
    script: &str,
    timeout_secs: u64,
    max_output_bytes: usize,
) -> Result<CommandOutput, RuntimeError> {
    let cancel = CancellationToken::new();
    match tokio::time::timeout(
        Duration::from_secs(timeout_secs),
        connection.run_command(script, cancel, max_output_bytes),
    )
    .await
    {
        Ok(result) => Ok(result?),
        Err(_) => Err(RuntimeError::InvalidArgument(
            "Compose 命令执行超时".to_owned(),
        )),
    }
}

async fn collect_compose_snapshot_with_connection(
    connection: &SshConnection,
    machine_id: &str,
    project: &str,
    files: &[String],
    reason: ComposeSnapshotReason,
    captured_at_unix: u64,
) -> Result<StoredComposeSnapshot, RuntimeError> {
    let cancel = CancellationToken::new();
    let client = connection.open_sftp(cancel).await?;
    let remote_files = read_remote_compose_files(&client, files).await;
    let _ = client.close().await;
    let remote_files = remote_files?;

    let state_script = build_compose_state_script(project, files)?;
    let output = run_compose_script(connection, &state_script, 45, 3 * 1024 * 1024).await?;
    if output.exit_status != Some(0) {
        let detail = redacted_compose_output(&output);
        return Err(RuntimeError::InvalidArgument(format!(
            "Compose 状态读取失败{}",
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        )));
    }
    let (project_status, services) =
        parse_compose_state_output(&String::from_utf8_lossy(&output.stdout))?;
    let total_config_bytes = remote_files.iter().map(|file| file.bytes.len()).sum();
    let config_files = remote_files
        .iter()
        .map(|file| ComposeSnapshotFileSummary {
            path: file.path.clone(),
            size: file.bytes.len(),
            sha256: sha256_hex(&file.bytes),
        })
        .collect::<Vec<_>>();
    let stored_files = remote_files
        .into_iter()
        .map(|file| StoredComposeConfigFile {
            path: file.path,
            size: file.bytes.len(),
            sha256: sha256_hex(&file.bytes),
            content_hex: hex_encode(&file.bytes),
        })
        .collect::<Vec<_>>();
    let snapshot = StoredComposeSnapshot {
        schema_version: COMPOSE_SNAPSHOT_SCHEMA_VERSION,
        summary: ComposeSnapshotSummary {
            id: next_compose_snapshot_id(captured_at_unix),
            machine_id: machine_id.to_owned(),
            project: project.to_owned(),
            captured_at_unix,
            reason,
            project_status,
            config_files,
            services,
            total_config_bytes,
        },
        files: stored_files,
    };
    validate_compose_snapshot_document(&snapshot, machine_id, project, Some(&snapshot.summary.id))?;
    Ok(snapshot)
}

pub(crate) async fn capture_compose_snapshot_with_config(
    config: &SshConfig,
    data_dir: &Path,
    machine_id: &str,
    project: &str,
    config_files: &str,
    reason: ComposeSnapshotReason,
) -> Result<ComposeSnapshotSummary, RuntimeError> {
    capture_compose_snapshot_with_config_preserving(
        config,
        data_dir,
        machine_id,
        project,
        config_files,
        reason,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn capture_compose_snapshot_with_config_preserving(
    config: &SshConfig,
    data_dir: &Path,
    machine_id: &str,
    project: &str,
    config_files: &str,
    reason: ComposeSnapshotReason,
    preserved_snapshot_id: Option<&str>,
) -> Result<ComposeSnapshotSummary, RuntimeError> {
    let machine_id = normalized_node_id(machine_id)?;
    validate_compose_project(project)?;
    let files = parse_compose_config_files(config_files)?;
    let captured_at_unix = now_unix_seconds();
    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(config, cancel.clone()).await?;
    let result = tokio::time::timeout(
        Duration::from_secs(90),
        collect_compose_snapshot_with_connection(
            &connection,
            &machine_id,
            project,
            &files,
            reason,
            captured_at_unix,
        ),
    )
    .await;
    let _ = connection.close().await;
    let snapshot = match result {
        Ok(snapshot) => snapshot?,
        Err(_) => {
            return Err(RuntimeError::InvalidArgument(
                "Compose 快照采集超时".to_owned(),
            ));
        }
    };
    let preserved = preserved_snapshot_id.into_iter().collect::<Vec<_>>();
    write_compose_snapshot_preserving(data_dir, &machine_id, project, &snapshot, &preserved)?;
    Ok(snapshot.summary)
}

pub(crate) async fn diff_compose_snapshot_with_current_with_config(
    config: &SshConfig,
    data_dir: &Path,
    machine_id: &str,
    project: &str,
    config_files: &str,
    snapshot_id: &str,
) -> Result<ComposeSnapshotDiff, RuntimeError> {
    let machine_id = normalized_node_id(machine_id)?;
    validate_compose_project(project)?;
    validate_compose_snapshot_id(snapshot_id)?;
    let base = load_compose_snapshot(data_dir, &machine_id, project, snapshot_id)?;
    let files = parse_compose_config_files(config_files)?;
    let captured_at_unix = now_unix_seconds();
    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(config, cancel.clone()).await?;
    let result = tokio::time::timeout(
        Duration::from_secs(90),
        collect_compose_snapshot_with_connection(
            &connection,
            &machine_id,
            project,
            &files,
            ComposeSnapshotReason::Manual,
            captured_at_unix,
        ),
    )
    .await;
    let _ = connection.close().await;
    let current = match result {
        Ok(snapshot) => snapshot?,
        Err(_) => {
            return Err(RuntimeError::InvalidArgument(
                "Compose 当前状态读取超时".to_owned(),
            ));
        }
    };
    diff_compose_snapshots(&base, &current, None)
}

async fn restore_remote_compose_files(
    connection: &SshConnection,
    files: &[RemoteComposeFile],
) -> Result<(), RuntimeError> {
    let cancel = CancellationToken::new();
    let client = connection.open_sftp(cancel).await?;
    let result = async {
        for file in files {
            let metadata = client.lstat(&file.path).await?;
            if metadata
                .as_ref()
                .is_some_and(|metadata| metadata.is_symlink)
            {
                return Err(RuntimeError::InvalidArgument(format!(
                    "回滚目标已变为符号链接: {}",
                    file.path
                )));
            }
            let stat = client.stat(&file.path).await?;
            client
                .write_file(&file.path, &file.bytes, stat.as_ref())
                .await?;
        }
        Ok::<_, RuntimeError>(())
    }
    .await;
    let _ = client.close().await;
    result
}

async fn rollback_compose_transaction(
    connection: &SshConnection,
    machine_id: &str,
    project: &str,
    files: &[String],
    original_files: &[RemoteComposeFile],
    pre_restore_document: &StoredComposeSnapshot,
) -> Result<(), RuntimeError> {
    restore_remote_compose_files(connection, original_files).await?;
    let reconcile = build_compose_reconcile_script(project, files, pre_restore_document)?;
    let output = run_compose_script(connection, &reconcile, 60, 64 * 1024).await?;
    if output.exit_status != Some(0) {
        let detail = redacted_compose_output(&output);
        return Err(RuntimeError::InvalidArgument(format!(
            "回滚 Compose 服务失败{}",
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        )));
    }
    let captured_at_unix = now_unix_seconds();
    let actual = collect_compose_snapshot_with_connection(
        connection,
        machine_id,
        project,
        files,
        ComposeSnapshotReason::Manual,
        captured_at_unix,
    )
    .await?;
    if !compose_files_match(pre_restore_document, &actual)
        || !compose_runtime_states_match(
            &pre_restore_document.summary.services,
            &actual.summary.services,
        )
    {
        return Err(RuntimeError::InvalidArgument(
            "回滚后状态校验失败".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) async fn restore_compose_snapshot_with_config(
    config: &SshConfig,
    data_dir: &Path,
    machine_id: &str,
    project: &str,
    config_files: &str,
    snapshot_id: &str,
) -> Result<String, RuntimeError> {
    let machine_id = normalized_node_id(machine_id)?;
    let ComposeRestoreSource {
        snapshot: target,
        contents: target_contents,
        files,
    } = load_compose_restore_source(data_dir, &machine_id, project, config_files, snapshot_id)?;
    let pre_restore = capture_compose_snapshot_with_config_preserving(
        config,
        data_dir,
        &machine_id,
        project,
        config_files,
        ComposeSnapshotReason::PreRestore,
        Some(snapshot_id),
    )
    .await?;
    let pre_restore_document =
        load_compose_snapshot(data_dir, &machine_id, project, &pre_restore.id)?;

    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(config, cancel.clone()).await?;
    let restore_result = tokio::time::timeout(
        Duration::from_secs(180),
        restore_compose_snapshot_transaction(
            &connection,
            &machine_id,
            project,
            &files,
            &target,
            &target_contents,
            &pre_restore,
            &pre_restore_document,
        ),
    )
    .await;
    let _ = connection.close().await;
    match restore_result {
        Ok(Ok(changed_services)) => Ok(format!(
            "Compose 项目 {project} 已回滚到快照 {snapshot_id}；已恢复 {} 个配置文件并重建/校验 {changed_services} 个服务状态；回滚前备份快照 {}",
            files.len(),
            pre_restore.id
        )),
        Ok(Err(error)) => Err(error),
        Err(_) => Err(RuntimeError::InvalidArgument(format!(
            "Compose 快照恢复事务超时；回滚前备份快照已保留：{}",
            pre_restore.id
        ))),
    }
}

struct ComposeRestoreSource {
    snapshot: StoredComposeSnapshot,
    contents: Vec<Vec<u8>>,
    files: Vec<String>,
}

fn load_compose_restore_source(
    data_dir: &Path,
    machine_id: &str,
    project: &str,
    config_files: &str,
    snapshot_id: &str,
) -> Result<ComposeRestoreSource, RuntimeError> {
    validate_compose_project(project)?;
    validate_compose_snapshot_id(snapshot_id)?;
    let files = parse_compose_config_files(config_files)?;
    let target = load_compose_snapshot(data_dir, machine_id, project, snapshot_id)?;
    if target
        .summary
        .config_files
        .iter()
        .map(|file| file.path.as_str())
        .ne(files.iter().map(String::as_str))
    {
        return Err(RuntimeError::InvalidArgument(
            "目标快照的 Compose 配置文件列表与当前项目不一致，拒绝写入".to_owned(),
        ));
    }
    let target_contents = target.file_contents()?;
    Ok(ComposeRestoreSource {
        snapshot: target,
        contents: target_contents,
        files,
    })
}

#[allow(clippy::too_many_arguments)]
async fn restore_compose_snapshot_transaction(
    connection: &SshConnection,
    machine_id: &str,
    project: &str,
    files: &[String],
    target: &StoredComposeSnapshot,
    target_contents: &[Vec<u8>],
    pre_restore: &ComposeSnapshotSummary,
    pre_restore_document: &StoredComposeSnapshot,
) -> Result<usize, RuntimeError> {
    let cancel = CancellationToken::new();
    let client = connection.open_sftp(cancel).await?;
    let original_files = match read_remote_compose_files(&client, files).await {
        Ok(files) => files,
        Err(error) => {
            let _ = client.close().await;
            return Err(error);
        }
    };
    let current_hashes = original_files
        .iter()
        .map(|file| sha256_hex(&file.bytes))
        .collect::<Vec<_>>();
    let expected_hashes = pre_restore_document
        .summary
        .config_files
        .iter()
        .map(|file| file.sha256.clone())
        .collect::<Vec<_>>();
    if current_hashes != expected_hashes {
        let _ = client.close().await;
        return Err(RuntimeError::InvalidArgument(format!(
            "Compose 配置在备份后发生变化，已取消恢复；回滚前备份快照 {}",
            pre_restore.id
        )));
    }
    let mut write_error = None;
    for (index, ((path, bytes), original)) in files
        .iter()
        .zip(target_contents)
        .zip(&original_files)
        .enumerate()
    {
        if let Err(error) = client.write_file(path, bytes, Some(&original.stat)).await {
            write_error = Some(RuntimeError::InvalidArgument(format!(
                "写入第 {} 个 Compose 配置文件失败: {error}",
                index + 1
            )));
            break;
        }
    }
    let _ = client.close().await;
    if let Some(error) = write_error {
        return match rollback_compose_transaction(
            connection,
            machine_id,
            project,
            files,
            &original_files,
            pre_restore_document,
        )
        .await
        {
            Ok(()) => Err(RuntimeError::InvalidArgument(format!(
                "{}；已自动恢复回滚前状态（备份快照 {}）",
                error, pre_restore.id
            ))),
            Err(rollback_error) => Err(RuntimeError::InvalidArgument(format!(
                "{}；自动恢复失败: {}（请使用回滚前快照 {} 手动恢复）",
                error, rollback_error, pre_restore.id
            ))),
        };
    }
    let reconcile = build_compose_reconcile_script(project, files, target)?;
    let reconcile_output = run_compose_script(connection, &reconcile, 60, 64 * 1024).await;
    let reconcile_error = match reconcile_output {
        Ok(output) if output.exit_status == Some(0) => None,
        Ok(output) => {
            let detail = redacted_compose_output(&output);
            Some(format!(
                "Compose 服务重建失败{}",
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(": {detail}")
                }
            ))
        }
        Err(error) => Some(error.to_string()),
    };
    let verify_result = if reconcile_error.is_none() {
        let captured_at_unix = now_unix_seconds();
        match collect_compose_snapshot_with_connection(
            connection,
            machine_id,
            project,
            files,
            ComposeSnapshotReason::Manual,
            captured_at_unix,
        )
        .await
        {
            Ok(actual)
                if compose_files_match(target, &actual)
                    && compose_runtime_states_match(
                        &target.summary.services,
                        &actual.summary.services,
                    ) =>
            {
                Ok(())
            }
            Ok(_) => Err("恢复后的配置或服务状态与目标快照不一致".to_owned()),
            Err(error) => Err(error.to_string()),
        }
    } else {
        Err("Compose 服务重建未完成，跳过恢复校验".to_owned())
    };
    if let Err(verify_error) = verify_result {
        let failure = reconcile_error.unwrap_or(verify_error);
        return match rollback_compose_transaction(
            connection,
            machine_id,
            project,
            files,
            &original_files,
            pre_restore_document,
        )
        .await
        {
            Ok(()) => Err(RuntimeError::InvalidArgument(format!(
                "{failure}；已自动恢复回滚前状态（备份快照 {}）",
                pre_restore.id
            ))),
            Err(rollback_error) => Err(RuntimeError::InvalidArgument(format!(
                "{failure}；自动恢复失败: {}（请使用回滚前快照 {} 手动恢复）",
                rollback_error, pre_restore.id
            ))),
        };
    }
    Ok(target.summary.services.len())
}

#[allow(dead_code)]
pub(crate) async fn run_operation(
    machine: &Machine,
    known_hosts_file: &Path,
    operation: &SystemOperation,
) -> Result<String, RuntimeError> {
    let command = operation.command()?;
    let config = build_ssh_config(machine, known_hosts_file)?;
    run_operation_with_command(&config, operation, &command).await
}

pub(crate) async fn run_operation_with_config(
    config: &SshConfig,
    operation: &SystemOperation,
) -> Result<String, RuntimeError> {
    let command = operation.command()?;
    run_operation_with_command(config, operation, &command).await
}

async fn run_operation_with_command(
    config: &SshConfig,
    operation: &SystemOperation,
    command: &str,
) -> Result<String, RuntimeError> {
    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(config, cancel.clone()).await?;
    let timeout = if matches!(operation, SystemOperation::ApplyNetworkConfig(_)) {
        Duration::from_secs(75)
    } else {
        Duration::from_secs(30)
    };
    let output = match tokio::time::timeout(
        timeout,
        connection.run_command(command, cancel.clone(), 64 * 1024),
    )
    .await
    {
        Ok(result) => result?,
        Err(_) => {
            let _ = connection.close().await;
            return Err(RuntimeError::InvalidArgument("系统操作请求超时".to_owned()));
        }
    };
    let _ = connection.close().await;
    let stdout = redact_command_output(&output.stdout);
    let stderr = redact_command_output(&output.stderr);
    if output.exit_status != Some(0) {
        let detail = if stderr.is_empty() { stdout } else { stderr };
        return Err(RuntimeError::InvalidArgument(format!(
            "{} 失败 (exit {:?}): {}",
            operation.label(),
            output.exit_status,
            detail.chars().take(2_000).collect::<String>()
        )));
    }
    let detail = if stdout.is_empty() { stderr } else { stdout };
    Ok(format!(
        "{} 已完成{}",
        operation.label(),
        if detail.is_empty() {
            String::new()
        } else {
            format!(": {}", detail.chars().take(2_000).collect::<String>())
        }
    ))
}

#[allow(dead_code)]
pub(crate) async fn collect_inventory(
    machine: &Machine,
    known_hosts_file: &Path,
) -> Result<SystemInventory, RuntimeError> {
    let config = build_ssh_config(machine, known_hosts_file)?;
    collect_inventory_with_config(&config).await
}

pub(crate) async fn collect_inventory_with_config(
    config: &SshConfig,
) -> Result<SystemInventory, RuntimeError> {
    let cancel = CancellationToken::new();
    let connection = SshConnection::connect(config, cancel.clone()).await?;
    let output = match tokio::time::timeout(
        Duration::from_secs(25),
        connection.run_command(INVENTORY_SCRIPT, cancel.clone(), 128 * 1024),
    )
    .await
    {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            let _ = connection.close().await;
            return Err(error.into());
        }
        Err(_) => {
            let _ = connection.close().await;
            return Err(RuntimeError::InvalidArgument("系统盘点请求超时".to_owned()));
        }
    };
    let _ = connection.close().await;
    if output.exit_status.is_some_and(|status| status != 0) && output.stdout.is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(RuntimeError::InvalidArgument(format!(
            "系统盘点命令失败 (exit {:?}): {}",
            output.exit_status,
            stderr.trim()
        )));
    }
    Ok(parse_inventory(&String::from_utf8_lossy(&output.stdout)))
}

fn parse_inventory(stdout: &str) -> SystemInventory {
    let mut inventory = SystemInventory::default();
    for line in stdout.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "HOST" => inventory.hostname = value.to_owned(),
            "OS" => inventory.os = value.to_owned(),
            "KERNEL" => inventory.kernel = value.to_owned(),
            "ARCH" => inventory.arch = value.to_owned(),
            "CORES" => inventory.cpu_cores = value.parse().ok(),
            "UPTIME" => inventory.uptime_seconds = value.parse().ok(),
            "LOAD" => {
                let parts = value
                    .split_whitespace()
                    .filter_map(|part| part.parse::<f32>().ok())
                    .collect::<Vec<_>>();
                if parts.len() == 3 {
                    inventory.load_average = Some((parts[0], parts[1], parts[2]));
                }
            }
            "MEMTOTAL" => inventory.memory_total = value.parse().ok(),
            "MEMAVAILABLE" => inventory.memory_available = value.parse().ok(),
            "DISKTOTAL" => inventory.disk_total = value.parse().ok(),
            "DISKUSED" => inventory.disk_used = value.parse().ok(),
            "IPS" => inventory.ip_addresses = parse_ip_list(value),
            "DNS" => inventory.dns_servers = parse_ip_list(value),
            "SWAPTOTAL" => inventory.swap_total = value.parse().ok(),
            "SWAPFREE" => inventory.swap_free = value.parse().ok(),
            "TIMEZONE" if !value.is_empty() => inventory.timezone = Some(value.to_owned()),
            "NTP" => inventory.ntp_synchronized = parse_bool(value),
            "NOWUTC" if !value.is_empty() => inventory.current_time_utc = Some(value.to_owned()),
            "NOWUNIX" => inventory.captured_at_unix = value.parse().ok(),
            "CPUSTAT" => {
                if let Some((total, idle)) = value.split_once(',') {
                    inventory.cpu_total_ticks = total.parse().ok();
                    inventory.cpu_idle_ticks = idle.parse().ok();
                }
            }
            "NETSTAT" => {
                if let Some((rx, tx)) = value.split_once(',') {
                    inventory.network_rx_bytes = rx.parse().ok();
                    inventory.network_tx_bytes = tx.parse().ok();
                }
            }
            _ => {}
        }
    }
    inventory.listening_ports =
        parse_listening_ports(section(stdout, "LISTEN_BEGIN", "LISTEN_END"));
    inventory.routes = parse_routes(section(stdout, "ROUTE_BEGIN", "ROUTE_END"));
    inventory.connections = parse_connections(section(stdout, "CONN_BEGIN", "CONN_END"));
    inventory.processes = parse_processes(section(stdout, "PROC_BEGIN", "PROC_END"));
    inventory.failed_units = section(stdout, "UNITS_BEGIN", "UNITS_END")
        .into_iter()
        .map(|line| line.trim().to_owned())
        .filter(|line| !line.is_empty())
        .collect();
    inventory.services = parse_services(section(stdout, "SERVICES_BEGIN", "SERVICES_END"));
    inventory.containers = parse_containers(section(stdout, "DOCKER_BEGIN", "DOCKER_END"));
    inventory.lvm_physical_volumes = parse_lvm_pvs(section(stdout, "LVM_PV_BEGIN", "LVM_PV_END"));
    inventory.lvm_volume_groups = parse_lvm_vgs(section(stdout, "LVM_VG_BEGIN", "LVM_VG_END"));
    inventory.lvm_logical_volumes = parse_lvm_lvs(section(stdout, "LVM_LV_BEGIN", "LVM_LV_END"));
    inventory.luks_volumes = parse_luks(section(stdout, "LUKS_BEGIN", "LUKS_END"));
    inventory.compose_projects =
        parse_compose_projects(section(stdout, "COMPOSE_BEGIN", "COMPOSE_END"));
    inventory.network_backends = section(stdout, "NETCFG_BEGIN", "NETCFG_END")
        .into_iter()
        .map(|line| line.trim().to_owned())
        .filter(|line| !line.is_empty())
        .take(24)
        .collect();
    inventory.network_vlans = parse_network_vlans(section(stdout, "VLAN_BEGIN", "VLAN_END"));
    inventory.network_interfaces = parse_network_interfaces(
        NetworkInterfaceSources {
            link_lines: section(stdout, "IFACE_BEGIN", "IFACE_END"),
            address_lines: section(stdout, "IFACE_ADDR_BEGIN", "IFACE_ADDR_END"),
            nmcli_lines: section(stdout, "NM_ACTIVE_BEGIN", "NM_ACTIVE_END"),
            netplan_lines: section(stdout, "NETMAP_BEGIN", "NETMAP_END"),
            networkd_lines: section(stdout, "NETWORKD_BEGIN", "NETWORKD_END"),
            networkd_map_lines: section(stdout, "NETWORKD_MAP_BEGIN", "NETWORKD_MAP_END"),
        },
        &inventory.network_backends,
        &inventory.network_vlans,
    );
    attach_interface_routes_and_dns(&mut inventory);
    inventory.threads = parse_threads(section(stdout, "THREADS_BEGIN", "THREADS_END"));
    inventory.mounts = parse_mounts(
        section(stdout, "DF_BEGIN", "DF_END"),
        section(stdout, "INODE_BEGIN", "INODE_END"),
    );
    inventory.swap_devices = parse_swap_devices(section(stdout, "SWAPS_BEGIN", "SWAPS_END"));
    inventory.recent_logs = section(stdout, "LOG_BEGIN", "LOG_END")
        .into_iter()
        .rev()
        .take(120)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(redact_sensitive_log_line)
        .collect();
    inventory
}

fn section<'a>(stdout: &'a str, begin: &str, end: &str) -> Vec<&'a str> {
    let mut lines = Vec::new();
    let mut inside = false;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed == begin {
            inside = true;
            continue;
        }
        if trimmed == end {
            inside = false;
            continue;
        }
        if inside && !trimmed.is_empty() {
            lines.push(line);
        }
    }
    lines
}

fn parse_ip_list(value: &str) -> Vec<String> {
    let mut addresses = Vec::new();
    for part in value.split(|ch: char| ch == ',' || ch.is_whitespace()) {
        let part = part.trim();
        if !part.is_empty() && !addresses.iter().any(|existing| existing == part) {
            addresses.push(part.to_owned());
        }
    }
    addresses
}

fn parse_listening_ports(lines: Vec<&str>) -> Vec<ListeningPort> {
    let mut ports = Vec::new();
    for line in lines {
        let Some((address, port)) = line.trim().rsplit_once(':') else {
            continue;
        };
        let Ok(port) = port.parse::<u16>() else {
            continue;
        };
        let address = if address.is_empty() { "*" } else { address };
        if !ports
            .iter()
            .any(|existing: &ListeningPort| existing.address == address && existing.port == port)
        {
            ports.push(ListeningPort {
                address: address.to_owned(),
                port,
            });
        }
    }
    ports
}

fn parse_processes(lines: Vec<&str>) -> Vec<ProcessInfo> {
    let mut processes = Vec::new();
    for line in lines {
        let mut parts = line.split_whitespace();
        let (Some(pid), Some(cpu), Some(memory)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };
        let command = parts.collect::<Vec<_>>().join(" ");
        if command.is_empty() {
            continue;
        }
        processes.push(ProcessInfo {
            pid,
            cpu: cpu.to_owned(),
            memory: memory.to_owned(),
            command,
        });
    }
    processes
}

fn parse_containers(lines: Vec<&str>) -> Vec<ContainerInfo> {
    let mut containers = Vec::new();
    for line in lines {
        let parts: Vec<&str> = line.trim().split('|').collect();
        if parts.len() != 3 {
            continue;
        }
        let name = parts[0].trim();
        if name.is_empty() {
            continue;
        }
        containers.push(ContainerInfo {
            name: name.to_owned(),
            image: parts[1].trim().to_owned(),
            status: parts[2].trim().to_owned(),
        });
    }
    containers
}

fn parse_lvm_pvs(lines: Vec<&str>) -> Vec<LvmPhysicalVolume> {
    lines
        .into_iter()
        .filter_map(|line| {
            let parts = line.split('|').map(str::trim).collect::<Vec<_>>();
            if parts.len() < 4 || parts[0].is_empty() {
                return None;
            }
            Some(LvmPhysicalVolume {
                device: parts[0].to_owned(),
                volume_group: parts[1].to_owned(),
                size: parts[2].parse().unwrap_or(0),
                free: parts[3].parse().unwrap_or(0),
            })
        })
        .take(32)
        .collect()
}

fn parse_lvm_vgs(lines: Vec<&str>) -> Vec<LvmVolumeGroup> {
    lines
        .into_iter()
        .filter_map(|line| {
            let parts = line.split('|').map(str::trim).collect::<Vec<_>>();
            if parts.len() < 5 || parts[0].is_empty() {
                return None;
            }
            Some(LvmVolumeGroup {
                name: parts[0].to_owned(),
                size: parts[1].parse().unwrap_or(0),
                free: parts[2].parse().unwrap_or(0),
                physical_volumes: parts[3].parse().unwrap_or(0),
                logical_volumes: parts[4].parse().unwrap_or(0),
            })
        })
        .take(32)
        .collect()
}

fn parse_lvm_lvs(lines: Vec<&str>) -> Vec<LvmLogicalVolume> {
    lines
        .into_iter()
        .filter_map(|line| {
            let parts = line.split('|').map(str::trim).collect::<Vec<_>>();
            if parts.len() < 5 || parts[0].is_empty() || parts[1].is_empty() {
                return None;
            }
            Some(LvmLogicalVolume {
                name: parts[0].to_owned(),
                volume_group: parts[1].to_owned(),
                size: parts[2].parse().unwrap_or(0),
                attributes: parts[3].to_owned(),
                path: parts[4].to_owned(),
            })
        })
        .take(64)
        .collect()
}

fn parse_luks(lines: Vec<&str>) -> Vec<LuksVolume> {
    lines
        .into_iter()
        .filter_map(|line| {
            let parts = line.split('|').map(str::trim).collect::<Vec<_>>();
            if parts.len() < 5 || parts[0].is_empty() {
                return None;
            }
            Some(LuksVolume {
                name: parts[0].to_owned(),
                kind: parts[1].to_owned(),
                filesystem: parts[2].to_owned(),
                size: parts[3].parse().unwrap_or(0),
                mountpoint: parts[4].to_owned(),
            })
        })
        .take(32)
        .collect()
}

fn parse_compose_projects(lines: Vec<&str>) -> Vec<ComposeProject> {
    lines
        .into_iter()
        .filter_map(|line| {
            let parts = line.split('|').map(str::trim).collect::<Vec<_>>();
            if parts.is_empty() || parts[0].is_empty() {
                return None;
            }
            Some(ComposeProject {
                name: parts[0].to_owned(),
                status: parts.get(1).copied().unwrap_or_default().to_owned(),
                config_files: parts.get(2).copied().unwrap_or_default().to_owned(),
            })
        })
        .take(32)
        .collect()
}

fn parse_threads(lines: Vec<&str>) -> Vec<ThreadInfo> {
    lines
        .into_iter()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let pid = parts.next()?.parse().ok()?;
            let parent_pid = parts.next()?.parse().ok()?;
            let tid = parts.next()?.parse().ok()?;
            let cpu = parts.next()?.to_owned();
            let state = parts.next()?.to_owned();
            let command = parts.collect::<Vec<_>>().join(" ");
            if command.is_empty() {
                return None;
            }
            Some(ThreadInfo {
                pid,
                parent_pid,
                tid,
                cpu,
                state,
                command,
            })
        })
        .take(20)
        .collect()
}

fn parse_network_vlans(lines: Vec<&str>) -> Vec<NetworkVlan> {
    lines
        .into_iter()
        .filter_map(|line| {
            let mut parts = line.split('|');
            let interface = parts.next()?.trim();
            let parent = parts.next()?.trim();
            let vlan_id = parts.next()?.trim().parse::<u16>().ok()?;
            if !valid_interface_record_name(interface)
                || !valid_interface_record_name(parent)
                || vlan_id == 0
                || vlan_id > 4_095
            {
                return None;
            }
            Some(NetworkVlan {
                interface: interface.to_owned(),
                parent: parent.to_owned(),
                vlan_id,
            })
        })
        .take(32)
        .collect()
}

struct NetworkInterfaceSources<'a> {
    link_lines: Vec<&'a str>,
    address_lines: Vec<&'a str>,
    nmcli_lines: Vec<&'a str>,
    netplan_lines: Vec<&'a str>,
    networkd_lines: Vec<&'a str>,
    networkd_map_lines: Vec<&'a str>,
}

fn parse_network_interfaces(
    sources: NetworkInterfaceSources<'_>,
    network_backends: &[String],
    vlans: &[NetworkVlan],
) -> Vec<NetworkInterfaceConfig> {
    let NetworkInterfaceSources {
        link_lines,
        address_lines,
        nmcli_lines,
        netplan_lines,
        networkd_lines,
        networkd_map_lines,
    } = sources;
    let mut interfaces: Vec<NetworkInterfaceConfig> = Vec::new();
    for line in link_lines.into_iter().take(64) {
        let mut parts = line.split('|');
        let name = parts.next().unwrap_or_default().trim();
        if !valid_interface_record_name(name) {
            continue;
        }
        let state = clean_interface_field(parts.next().unwrap_or_default(), 24);
        let mac = clean_interface_field(parts.next().unwrap_or_default(), 32);
        let mtu = parts
            .next()
            .and_then(|value| value.trim().parse::<u32>().ok())
            .filter(|mtu| (68..=65_535).contains(mtu));
        interfaces.push(NetworkInterfaceConfig {
            name: name.to_owned(),
            state: state.unwrap_or_default(),
            mac_address: mac.filter(|value| {
                value.len() == 17
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit() || byte == b':')
            }),
            mtu,
            ..NetworkInterfaceConfig::default()
        });
    }
    for line in address_lines.into_iter().take(128) {
        let mut parts = line.split('|');
        let name = parts.next().unwrap_or_default().trim();
        let family = parts.next().unwrap_or_default().trim();
        let address = parts.next().unwrap_or_default().trim();
        if !valid_interface_record_name(name)
            || !matches!(family, "4" | "6")
            || address.len() > 64
            || !address.contains('/')
            || address.chars().any(char::is_control)
        {
            continue;
        }
        let interface = ensure_network_interface(&mut interfaces, name);
        if interface.addresses.len() < 16 && !interface.addresses.iter().any(|item| item == address)
        {
            interface.addresses.push(address.to_owned());
        }
    }
    for vlan in vlans {
        let interface = ensure_network_interface(&mut interfaces, &vlan.interface);
        interface.parent = Some(vlan.parent.clone());
        interface.vlan_id = Some(vlan.vlan_id);
    }
    for line in nmcli_lines.into_iter().take(32) {
        let Some((connection, method)) = line.rsplit_once('|') else {
            continue;
        };
        let fields = split_nmcli_terse(connection);
        let [name, device, connection_type] = fields.as_slice() else {
            continue;
        };
        if !valid_interface_record_name(device) {
            continue;
        }
        let interface = ensure_network_interface(&mut interfaces, device);
        interface.backend = Some("NetworkManager".to_owned());
        if let Some(profile) = clean_interface_field(name, 128) {
            interface.profile = Some(profile);
        }
        let method = method.trim().to_ascii_lowercase();
        if method.contains("auto") {
            interface.dhcp = Some(true);
        } else if method.contains("manual") {
            interface.dhcp = Some(false);
        }
        if interface.state.is_empty() && connection_type.to_ascii_lowercase().contains("ethernet") {
            interface.state = "connected".to_owned();
        }
    }
    for line in netplan_lines.into_iter().take(64) {
        let Some((interface_name, file)) = line.split_once('|') else {
            continue;
        };
        let interface_name = interface_name.trim();
        let file = file.trim();
        if !valid_interface_record_name(interface_name)
            || !file.starts_with("/etc/netplan/")
            || file.len() > 512
            || file.chars().any(char::is_control)
            || file.split('/').any(|part| matches!(part, "." | ".."))
        {
            continue;
        }
        let interface = ensure_network_interface(&mut interfaces, interface_name);
        interface.backend = Some("netplan".to_owned());
        interface.config_file = Some(file.to_owned());
    }
    for line in networkd_lines.into_iter().take(64) {
        let name = line.trim();
        if !valid_interface_record_name(name) {
            continue;
        }
        let interface = ensure_network_interface(&mut interfaces, name);
        if interface.backend.is_none() {
            interface.backend = Some("systemd-networkd".to_owned());
        }
    }
    for line in networkd_map_lines.into_iter().take(64) {
        let Some((interface_name, file)) = line.split_once('|') else {
            continue;
        };
        let interface_name = interface_name.trim();
        let file = file.trim();
        if !valid_interface_record_name(interface_name)
            || !file.starts_with("/etc/systemd/network/")
            || file.len() > 512
            || file.chars().any(char::is_control)
            || file.split('/').any(|part| matches!(part, "." | ".."))
        {
            continue;
        }
        let interface = ensure_network_interface(&mut interfaces, interface_name);
        if interface.backend.is_none() {
            interface.backend = Some("systemd-networkd".to_owned());
        }
        if interface.backend.as_deref() == Some("systemd-networkd") {
            match interface.config_file.as_mut() {
                Some(files)
                    if !files.split(',').any(|existing| existing.trim() == file)
                        && files.len().saturating_add(file.len()).saturating_add(2) <= 1_024 =>
                {
                    files.push_str(", ");
                    files.push_str(file);
                }
                None => interface.config_file = Some(file.to_owned()),
                _ => {}
            }
        }
    }
    let has_netplan = network_backends
        .iter()
        .any(|backend| backend.trim_start().starts_with("netplan|"));
    if has_netplan {
        for interface in &mut interfaces {
            if interface.backend.is_none() && interface.name != "lo" {
                interface.backend = Some("netplan".to_owned());
            }
        }
    }
    interfaces.truncate(64);
    interfaces
}

fn attach_interface_routes_and_dns(inventory: &mut SystemInventory) {
    let interface_count = inventory.network_interfaces.len();
    let default_interfaces = inventory
        .routes
        .iter()
        .filter(|route| route.destination == "default")
        .filter_map(|route| {
            let interface = route.interface.as_deref()?;
            let gateway = route.gateway.as_ref()?;
            Some((interface.to_owned(), gateway.clone()))
        })
        .collect::<Vec<_>>();
    for interface in &mut inventory.network_interfaces {
        if interface.gateway.is_none() {
            interface.gateway = default_interfaces
                .iter()
                .find(|(name, _)| name == &interface.name)
                .map(|(_, gateway)| gateway.clone());
        }
        if interface.dns_servers.is_empty() && (interface.gateway.is_some() || interface_count == 1)
        {
            interface.dns_servers = inventory.dns_servers.iter().take(8).cloned().collect();
        }
    }
}

fn valid_interface_record_name(value: &str) -> bool {
    let mut bytes = value.bytes();
    (1..=15).contains(&value.len())
        && bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && bytes
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b':' | b'-'))
}

fn clean_interface_field(value: &str, maximum: usize) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(trimmed.chars().take(maximum).collect())
}

fn ensure_network_interface<'a>(
    interfaces: &'a mut Vec<NetworkInterfaceConfig>,
    name: &str,
) -> &'a mut NetworkInterfaceConfig {
    if let Some(index) = interfaces
        .iter()
        .position(|interface| interface.name == name)
    {
        return &mut interfaces[index];
    }
    interfaces.push(NetworkInterfaceConfig {
        name: name.to_owned(),
        ..NetworkInterfaceConfig::default()
    });
    interfaces
        .last_mut()
        .expect("network interface was just inserted")
}

fn split_nmcli_terse(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut escaped = false;
    for character in line.chars() {
        if escaped {
            fields
                .last_mut()
                .expect("terse field exists")
                .push(character);
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else if character == ':' {
            fields.push(String::new());
        } else {
            fields
                .last_mut()
                .expect("terse field exists")
                .push(character);
        }
    }
    if escaped {
        fields.last_mut().expect("terse field exists").push('\\');
    }
    fields
}

fn parse_optional_u64(value: &str) -> Option<u64> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed == "-" {
        return None;
    }
    trimmed.parse().ok()
}

fn parse_percent(value: &str) -> Option<u8> {
    let trimmed = value.trim().trim_end_matches('%');
    if trimmed.is_empty() || trimmed == "-" {
        return None;
    }
    trimmed.parse().ok()
}

fn unescape_fs_path(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\'
            && index + 3 < bytes.len()
            && bytes[index + 1..index + 4]
                .iter()
                .all(|byte| matches!(byte, b'0'..=b'7'))
            && let Ok(decoded) = u8::from_str_radix(&value[index + 1..index + 4], 8)
            && decoded.is_ascii()
        {
            output.push(decoded as char);
            index += 4;
            continue;
        }
        let Some(character) = value[index..].chars().next() else {
            break;
        };
        output.push(character);
        index += character.len_utf8();
    }
    output
}

fn parse_mounts(mount_lines: Vec<&str>, inode_lines: Vec<&str>) -> Vec<MountInfo> {
    let mut inodes = std::collections::HashMap::new();
    for line in inode_lines {
        let parts: Vec<&str> = line.trim().split('|').collect();
        if parts.len() < 6 {
            continue;
        }
        let target = unescape_fs_path(parts[5].trim());
        if target.is_empty() {
            continue;
        }
        inodes.insert(
            target,
            (
                parse_optional_u64(parts[1]),
                parse_optional_u64(parts[2]),
                parse_percent(parts[4]),
            ),
        );
    }
    let mut mounts = Vec::new();
    for line in mount_lines {
        let parts: Vec<&str> = line.trim().split('|').collect();
        if parts.len() < 8 {
            continue;
        }
        let target = unescape_fs_path(parts[6].trim());
        if target.is_empty() || !target.starts_with('/') {
            continue;
        }
        if mounts
            .iter()
            .any(|mount: &MountInfo| mount.target == target)
        {
            continue;
        }
        let (inodes, inodes_used, inodes_percent) =
            inodes.get(&target).copied().unwrap_or_default();
        mounts.push(MountInfo {
            source: unescape_fs_path(parts[0].trim()),
            fs_type: parts[1].trim().to_owned(),
            target,
            size: parse_optional_u64(parts[2]),
            used: parse_optional_u64(parts[3]),
            available: parse_optional_u64(parts[4]),
            usage_percent: parse_percent(parts[5]),
            read_only: parts[7].trim() == "ro",
            inodes,
            inodes_used,
            inodes_percent,
        });
    }
    mounts
}

fn parse_swap_devices(lines: Vec<&str>) -> Vec<SwapDevice> {
    let mut devices = Vec::new();
    for line in lines {
        let parts: Vec<&str> = line.trim().split('|').collect();
        if parts.len() < 4 {
            continue;
        }
        let path = unescape_fs_path(parts[0].trim());
        if path.is_empty() {
            continue;
        }
        let size = parse_optional_u64(parts[2])
            .unwrap_or(0)
            .saturating_mul(1024);
        let used = parse_optional_u64(parts[3])
            .unwrap_or(0)
            .saturating_mul(1024);
        devices.push(SwapDevice {
            path,
            kind: parts[1].trim().to_owned(),
            size,
            used,
        });
    }
    devices
}

fn parse_services(lines: Vec<&str>) -> Vec<ServiceInfo> {
    let mut services = Vec::new();
    for line in lines {
        let line = line.trim_start_matches([' ', '●', '*']);
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 || !parts[0].ends_with(".service") {
            continue;
        }
        if services
            .iter()
            .any(|service: &ServiceInfo| service.unit == parts[0])
        {
            continue;
        }
        services.push(ServiceInfo {
            unit: parts[0].to_owned(),
            load: parts[1].to_owned(),
            active: parts[2].to_owned(),
            sub: parts[3].to_owned(),
            description: parts[4..].join(" "),
        });
    }
    services
}

fn parse_connections(lines: Vec<&str>) -> Vec<NetworkConnection> {
    let mut connections = Vec::new();
    for line in lines {
        let parts: Vec<&str> = line.trim().splitn(5, '|').collect();
        if parts.len() < 5 {
            continue;
        }
        let protocol = parts[0].trim();
        let state = parts[1].trim();
        let local = parts[2].trim();
        let peer = parts[3].trim();
        if protocol.is_empty() || local.is_empty() || peer.is_empty() {
            continue;
        }
        connections.push(NetworkConnection {
            protocol: protocol.to_owned(),
            state: state.to_owned(),
            local: local.to_owned(),
            peer: peer.to_owned(),
            process: parts[4].trim().to_owned(),
        });
    }
    connections
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "yes" | "true" | "1" => Some(true),
        "no" | "false" | "0" => Some(false),
        _ => None,
    }
}

fn parse_routes(lines: Vec<&str>) -> Vec<RouteInfo> {
    let mut routes = Vec::new();
    for line in lines {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let Some(destination) = parts.first() else {
            continue;
        };
        let value_after = |key: &str| {
            parts
                .windows(2)
                .find(|pair| pair[0] == key)
                .map(|pair| pair[1].to_owned())
        };
        routes.push(RouteInfo {
            destination: (*destination).to_owned(),
            gateway: value_after("via"),
            interface: value_after("dev"),
        });
    }
    routes
}

fn redact_command_output(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(redact_sensitive_log_line)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

fn redact_sensitive_log_line(line: &str) -> String {
    let trimmed = line.trim_end();
    if trimmed.to_ascii_lowercase().contains("private key") {
        return "[REDACTED PRIVATE KEY]".to_owned();
    }
    let line = redact_url_credentials(trimmed);
    const SENSITIVE_KEYS: [&str; 10] = [
        "password",
        "passwd",
        "pwd",
        "token",
        "secret",
        "api_key",
        "apikey",
        "access_key",
        "authorization",
        "cookie",
    ];
    let tokens = line.split_whitespace().collect::<Vec<_>>();
    let mut output: Vec<String> = Vec::new();
    let mut redact_next = false;
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index];
        if redact_next {
            let lower = token.to_ascii_lowercase();
            redact_next = lower.trim_matches(|character: char| !character.is_ascii_alphanumeric())
                == "bearer"
                || lower.trim_matches(|character: char| !character.is_ascii_alphanumeric())
                    == "basic";
            output.push("[REDACTED]".to_owned());
            index += 1;
            continue;
        }
        let lower = token.to_ascii_lowercase();
        let sensitive = SENSITIVE_KEYS.iter().find_map(|key| {
            let position = lower.find(key)?;
            let after = position + key.len();
            let boundary = token[after..].chars().next();
            if boundary.is_some_and(|character| character.is_ascii_alphanumeric()) {
                return None;
            }
            Some((position, after))
        });
        let Some((position, after)) = sensitive else {
            output.push(token.to_owned());
            index += 1;
            continue;
        };
        // `password=value` / `authorization: value` inside one token.
        if let Some(separator) = token[after..].find(['=', ':']) {
            let separator = after + separator;
            let value = token[separator + 1..]
                .trim_matches(|character: char| {
                    matches!(character, '"' | '\'' | ',' | ';' | '{' | '}' | '[' | ']')
                })
                .to_owned();
            let prefix = &token[..=separator];
            let redact_following = value.is_empty()
                || value.eq_ignore_ascii_case("bearer")
                || value.eq_ignore_ascii_case("basic");
            if redact_following {
                output.push(format!("{prefix} [REDACTED]"));
                redact_next = true;
            } else {
                output.push(format!("{prefix}[REDACTED]"));
            }
            index += 1;
            continue;
        }
        // `password = secret` / `password : secret`: the separator is its own token.
        let bare_key = lower
            .trim_matches(|character: char| !character.is_ascii_alphanumeric() && character != '_');
        if SENSITIVE_KEYS.contains(&bare_key) && index + 1 < tokens.len() {
            let next = tokens[index + 1];
            if let Some(separator) = next.chars().next().filter(|c| *c == '=' || *c == ':') {
                let attached = next[separator.len_utf8()..].trim_matches(|character: char| {
                    matches!(character, '"' | '\'' | ',' | ';' | '{' | '}' | '[' | ']')
                });
                output.push(token.to_owned());
                output.push(separator.to_string());
                if attached.is_empty() {
                    if let Some(value) = tokens.get(index + 2) {
                        let bare = value
                            .trim_matches(|character: char| !character.is_ascii_alphanumeric())
                            .to_ascii_lowercase();
                        redact_next = bare == "bearer" || bare == "basic";
                        output.push("[REDACTED]".to_owned());
                        index += 3;
                        continue;
                    }
                    output.push("[REDACTED]".to_owned());
                    index += 2;
                    continue;
                }
                let bare = attached.to_ascii_lowercase();
                redact_next = bare == "bearer" || bare == "basic";
                output.push("[REDACTED]".to_owned());
                index += 2;
                continue;
            }
        }
        // Keep the key (and punctuation) but hide everything from it onward in
        // this token when it is a bare assignment such as `password:`.
        let masked = format!("{}{}", &token[..position], "[REDACTED]");
        output.push(masked);
        index += 1;
    }
    output.join(" ")
}

fn redact_url_credentials(line: &str) -> String {
    let mut output = line.to_owned();
    let mut search_from = 0_usize;
    while let Some(relative) = output[search_from..].find("://") {
        let start = search_from + relative + 3;
        let authority_end = output[start..]
            .find(|character: char| {
                character.is_whitespace()
                    || matches!(character, '/' | '?' | '#' | '"' | '\'' | '<' | '>')
            })
            .map_or(output.len(), |offset| start + offset);
        let relative_at = output[start..authority_end].rfind('@');
        if let Some(relative_at) = relative_at {
            let at = start + relative_at;
            if let Some(relative_colon) = output[start..at].find(':') {
                let colon = start + relative_colon;
                output.replace_range(colon + 1..at, "[REDACTED]");
                search_from = colon + 1 + "[REDACTED]".len() + 1;
                continue;
            }
            search_from = at + 1;
        } else {
            search_from = authority_end.max(start);
        }
        if search_from >= output.len() {
            break;
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::Arc;

    use orbit_domain::{MachineInput, SecretString};
    use rand::rngs::ThreadRng;
    use russh::keys::{Algorithm, PrivateKey};
    use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session};
    use russh::{Channel, ChannelId};
    use tokio::net::TcpListener;
    use tokio::task::JoinSet;

    use super::*;
    use crate::runtime::{NativeRuntime, RuntimePaths};

    const INVENTORY_OUTPUT: &str = "HOST=edge-node\nOS=Debian GNU/Linux 12\nKERNEL=Linux 6.1.0\nARCH=x86_64\nCORES=4\nUPTIME=86400\nLOAD=0.42 0.31 0.25\nMEMTOTAL=8589934592\nMEMAVAILABLE=4294967296\nDISKTOTAL=107374182400\nDISKUSED=42949672960\n";

    struct EmbeddedExecServer {
        address: SocketAddr,
        cancel: CancellationToken,
        commands: Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl Drop for EmbeddedExecServer {
        fn drop(&mut self) {
            self.cancel.cancel();
        }
    }

    const DETAILS_OUTPUT: &str = concat!(
        "HOST=edge-node\nOS=Debian GNU/Linux 12\nKERNEL=Linux 6.1.0\nARCH=x86_64\nCORES=4\nUPTIME=86400\nLOAD=0.42 0.31 0.25\nMEMTOTAL=8589934592\nMEMAVAILABLE=4294967296\nDISKTOTAL=107374182400\nDISKUSED=42949672960\n",
        "IPS=10.0.12.8 172.17.0.1\n",
        "DNS=10.0.12.2,1.1.1.1\nSWAPTOTAL=2147483648\nSWAPFREE=1610612736\n",
        "TIMEZONE=Asia/Shanghai\nNTP=yes\nNOWUTC=2026-12-31T19:00:00Z\n",
        "NOWUNIX=1798734000\nCPUSTAT=100000,70000\nNETSTAT=4096000,1024000\n",
        "DF_BEGIN\n/dev/vda1|ext4|107374182400|42949672960|64424509440|40%|/|rw\n/dev/vdb1|ext4|214748364800|10737418240|204010946560|5%|/mnt/data|ro\nDF_END\n",
        "INODE_BEGIN\n/dev/vda1|6553600|655360|5898240|10%|/\n/dev/vdb1|13107200|65536|13041664|1%|/mnt/data\nINODE_END\n",
        "SWAPS_BEGIN\n/swapfile|file|2097152|524288|-2\nSWAPS_END\n",
        "LISTEN_BEGIN\n0.0.0.0:22\n[::]:443\n127.0.0.1:5432\n\nLISTEN_END\n",
        "ROUTE_BEGIN\ndefault via 10.0.12.1 dev eth0 proto dhcp metric 100\n10.0.12.0/24 dev eth0 proto kernel scope link\nROUTE_END\n",
        "CONN_BEGIN\ntcp|ESTAB|10.0.12.8:22|10.0.12.2:54321|users:((\"sshd\",pid=42,fd=3))\nudp|UNCONN|127.0.0.53:53|0.0.0.0:*|\nCONN_END\n",
        "PROC_BEGIN\n 1201 12.5 3.2 nginx\n  842  4.0 1.5 postgres: wal writer\nPROC_END\n",
        "UNITS_BEGIN\nnginx.service loaded failed failed A high performance web server\nUNITS_END\n",
        "SERVICES_BEGIN\nnginx.service loaded failed failed A high performance web server\nssh.service loaded active running OpenBSD Secure Shell server\nSERVICES_END\n",
        "DOCKER_BEGIN\ngateway-proxy|nginx:1.27|Up 18 days\nDOCKER_END\n",
        "LVM_PV_BEGIN\n/dev/vdb|vg-data|536870912000|68719476736\nLVM_PV_END\n",
        "LVM_VG_BEGIN\nvg-data|536870912000|68719476736|1|1\nLVM_VG_END\n",
        "LVM_LV_BEGIN\ndata|vg-data|468151435264|-wi-a-----|/dev/vg-data/data\nLVM_LV_END\n",
        "LUKS_BEGIN\nluks-backup|crypt|LVM2_member|274877906944|\nLUKS_END\n",
        "COMPOSE_BEGIN\nedge-stack|running(2)|/srv/edge/compose.yaml\nCOMPOSE_END\n",
        "NETCFG_BEGIN\nnetplan|/etc/netplan/00-installer-config.yaml\nNETCFG_END\n",
        "IFACE_BEGIN\n",
        "eth0|UP|52:54:00:12:34:56|1500\n",
        "eth1|UP|52:54:00:ab:cd:ef|9000\n",
        "lo|UNKNOWN|00:00:00:00:00:00|65536\n",
        "eth0.120|UP|52:54:00:12:34:56|1500\n",
        "IFACE_END\n",
        "IFACE_ADDR_BEGIN\n",
        "eth0|4|10.0.12.8/24\n",
        "eth0|6|fd00:12::8/64\n",
        "eth1|4|172.17.0.10/24\n",
        "eth0.120|4|10.120.0.2/24\n",
        "IFACE_ADDR_END\n",
        "VLAN_BEGIN\neth0.120|eth0|120\nVLAN_END\n",
        "NM_ACTIVE_BEGIN\nlan-uplink:eth1:802-3-ethernet|auto\nNM_ACTIVE_END\n",
        "NETMAP_BEGIN\neth0|/etc/netplan/00-installer-config.yaml\neth0.120|/etc/netplan/00-installer-config.yaml\nNETMAP_END\n",
        "NETWORKD_BEGIN\neth1\nNETWORKD_END\n",
        "THREADS_BEGIN\n1201 1 1201 12.5 Sl nginx\n1201 1 1208 2.0 Sl nginx worker\nTHREADS_END\n",
        "LOG_BEGIN\n2026-12-31T19:00:00Z edge-node app[42]: password=supersecret token=abc Authorization: Bearer xyz\n2026-12-31T19:00:01Z edge-node web[43]: connect https://deploy:topsecret@example.test/app\n2026-12-31T19:00:02Z edge-node systemd[1]: Started nginx.service.\nLOG_END\n"
    );

    impl EmbeddedExecServer {
        async fn start(mut rng: ThreadRng, output: &'static str) -> Self {
            let host_key = PrivateKey::random(&mut rng, Algorithm::Ed25519).expect("host key");
            let mut config = server::Config::default();
            config.keys = vec![host_key];
            config.auth_rejection_time = Duration::from_millis(10);
            config.auth_rejection_time_initial = Some(Duration::from_millis(10));
            config.inactivity_timeout = Some(Duration::from_secs(10));
            config.preferred = russh::Preferred {
                kex: std::borrow::Cow::Owned(vec![russh::kex::CURVE25519]),
                ..Default::default()
            };
            let config = Arc::new(config);
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind exec");
            let address = listener.local_addr().expect("exec addr");
            let cancel = CancellationToken::new();
            let shutdown = cancel.clone();
            let commands = Arc::new(std::sync::Mutex::new(Vec::new()));
            let commands_for_loop = Arc::clone(&commands);
            tokio::spawn(async move {
                let mut tasks = JoinSet::new();
                loop {
                    tokio::select! {
                        _ = shutdown.cancelled() => break,
                        Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                        accepted = listener.accept() => match accepted {
                            Ok((socket, _)) => {
                                let config = Arc::clone(&config);
                                let commands = Arc::clone(&commands_for_loop);
                                tasks.spawn(async move {
                                    let handler = ExecServerHandler { output, commands };
                                    if let Ok((_handle, session)) =
                                        server::start_stream(config, socket, handler).await
                                    {
                                        let _ = session.await;
                                    }
                                });
                            }
                            Err(_) => break,
                        }
                    }
                }
                tasks.abort_all();
                while tasks.join_next().await.is_some() {}
            });
            Self {
                address,
                cancel,
                commands,
            }
        }
    }

    struct ExecServerHandler {
        output: &'static str,
        commands: Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl server::Handler for ExecServerHandler {
        type Error = russh::Error;

        async fn auth_password(
            &mut self,
            _user: &str,
            _password: &str,
        ) -> Result<Auth, Self::Error> {
            Ok(Auth::Accept)
        }

        async fn channel_open_session(
            &mut self,
            _channel: Channel<Msg>,
            reply: ChannelOpenHandle,
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            reply.accept().await;
            Ok(())
        }

        async fn exec_request(
            &mut self,
            channel: ChannelId,
            data: &[u8],
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            if let Ok(mut commands) = self.commands.lock() {
                commands.push(String::from_utf8_lossy(data).into_owned());
            }
            session.channel_success(channel)?;
            session.data(channel, self.output.as_bytes().to_vec())?;
            let _ = session.exit_status_request(channel, 0);
            session.close(channel)?;
            Ok(())
        }
    }

    #[test]
    fn collects_inventory_from_remote_exec_output() {
        let server_runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("server runtime");
        let server =
            server_runtime.block_on(EmbeddedExecServer::start(rand::rng(), INVENTORY_OUTPUT));
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let node = runtime
            .create_node_blocking(MachineInput {
                name: Some("Exec Node".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("orbit".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("exec-password")),
                ..MachineInput::default()
            })
            .expect("create node");
        let node_id = node.id.to_string();
        let probe = runtime.probe_host_key_blocking(&node_id).expect("probe");
        runtime
            .trust_host_key_blocking(&node_id, &probe)
            .expect("trust");

        let inventory = runtime
            .system_inventory_blocking(&node_id)
            .expect("inventory");
        assert_eq!(inventory.hostname, "edge-node");
        assert_eq!(inventory.os, "Debian GNU/Linux 12");
        assert_eq!(inventory.kernel, "Linux 6.1.0");
        assert_eq!(inventory.arch, "x86_64");
        assert_eq!(inventory.cpu_cores, Some(4));
        assert_eq!(inventory.uptime_seconds, Some(86_400));
        assert_eq!(inventory.load_average, Some((0.42, 0.31, 0.25)));
        assert_eq!(inventory.memory_total, Some(8_589_934_592));
        assert_eq!(inventory.memory_used(), Some(4_294_967_296));
        assert_eq!(inventory.disk_total, Some(107_374_182_400));
        assert_eq!(inventory.disk_used, Some(42_949_672_960));
        assert!(inventory.ip_addresses.is_empty());
        assert!(inventory.dns_servers.is_empty());
        assert!(inventory.routes.is_empty());
        assert_eq!(inventory.swap_total, None);
        assert_eq!(inventory.swap_used(), None);
        assert_eq!(inventory.timezone, None);
        assert_eq!(inventory.ntp_synchronized, None);
        assert_eq!(inventory.current_time_utc, None);
        assert!(inventory.listening_ports.is_empty());
        assert!(inventory.connections.is_empty());
        assert!(inventory.processes.is_empty());
        assert!(inventory.failed_units.is_empty());
        assert!(inventory.services.is_empty());
        assert!(inventory.containers.is_empty());
        assert!(inventory.mounts.is_empty());
        assert!(inventory.swap_devices.is_empty());
        assert!(inventory.recent_logs.is_empty());
    }

    #[test]
    fn collects_network_ports_processes_units_and_containers() {
        let server_runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("server runtime");
        let server =
            server_runtime.block_on(EmbeddedExecServer::start(rand::rng(), DETAILS_OUTPUT));
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let node = runtime
            .create_node_blocking(MachineInput {
                name: Some("Exec Details Node".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("orbit".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("exec-password")),
                ..MachineInput::default()
            })
            .expect("create node");
        let node_id = node.id.to_string();
        let probe = runtime.probe_host_key_blocking(&node_id).expect("probe");
        runtime
            .trust_host_key_blocking(&node_id, &probe)
            .expect("trust");

        let inventory = runtime
            .system_inventory_blocking(&node_id)
            .expect("inventory");
        assert_eq!(inventory.ip_addresses, vec!["10.0.12.8", "172.17.0.1"]);
        assert_eq!(inventory.dns_servers, vec!["10.0.12.2", "1.1.1.1"]);
        assert_eq!(
            inventory.routes,
            vec![
                RouteInfo {
                    destination: "default".to_owned(),
                    gateway: Some("10.0.12.1".to_owned()),
                    interface: Some("eth0".to_owned()),
                },
                RouteInfo {
                    destination: "10.0.12.0/24".to_owned(),
                    gateway: None,
                    interface: Some("eth0".to_owned()),
                },
            ]
        );
        assert_eq!(inventory.swap_total, Some(2_147_483_648));
        assert_eq!(inventory.swap_used(), Some(536_870_912));
        assert_eq!(inventory.timezone.as_deref(), Some("Asia/Shanghai"));
        assert_eq!(inventory.ntp_synchronized, Some(true));
        assert_eq!(
            inventory.current_time_utc.as_deref(),
            Some("2026-12-31T19:00:00Z")
        );
        assert_eq!(inventory.captured_at_unix, Some(1_798_734_000));
        assert_eq!(inventory.cpu_total_ticks, Some(100_000));
        assert_eq!(inventory.cpu_idle_ticks, Some(70_000));
        assert_eq!(inventory.network_rx_bytes, Some(4_096_000));
        assert_eq!(inventory.network_tx_bytes, Some(1_024_000));
        assert_eq!(
            inventory.listening_ports,
            vec![
                ListeningPort {
                    address: "0.0.0.0".to_owned(),
                    port: 22,
                },
                ListeningPort {
                    address: "[::]".to_owned(),
                    port: 443,
                },
                ListeningPort {
                    address: "127.0.0.1".to_owned(),
                    port: 5432,
                },
            ]
        );
        assert_eq!(
            inventory.connections,
            vec![
                NetworkConnection {
                    protocol: "tcp".to_owned(),
                    state: "ESTAB".to_owned(),
                    local: "10.0.12.8:22".to_owned(),
                    peer: "10.0.12.2:54321".to_owned(),
                    process: "users:((\"sshd\",pid=42,fd=3))".to_owned(),
                },
                NetworkConnection {
                    protocol: "udp".to_owned(),
                    state: "UNCONN".to_owned(),
                    local: "127.0.0.53:53".to_owned(),
                    peer: "0.0.0.0:*".to_owned(),
                    process: String::new(),
                },
            ]
        );
        assert_eq!(
            inventory.processes,
            vec![
                ProcessInfo {
                    pid: 1201,
                    cpu: "12.5".to_owned(),
                    memory: "3.2".to_owned(),
                    command: "nginx".to_owned(),
                },
                ProcessInfo {
                    pid: 842,
                    cpu: "4.0".to_owned(),
                    memory: "1.5".to_owned(),
                    command: "postgres: wal writer".to_owned(),
                },
            ]
        );
        assert_eq!(
            inventory.failed_units,
            vec!["nginx.service loaded failed failed A high performance web server"]
        );
        assert_eq!(
            inventory.services,
            vec![
                ServiceInfo {
                    unit: "nginx.service".to_owned(),
                    load: "loaded".to_owned(),
                    active: "failed".to_owned(),
                    sub: "failed".to_owned(),
                    description: "A high performance web server".to_owned(),
                },
                ServiceInfo {
                    unit: "ssh.service".to_owned(),
                    load: "loaded".to_owned(),
                    active: "active".to_owned(),
                    sub: "running".to_owned(),
                    description: "OpenBSD Secure Shell server".to_owned(),
                },
            ]
        );
        assert_eq!(
            inventory.containers,
            vec![ContainerInfo {
                name: "gateway-proxy".to_owned(),
                image: "nginx:1.27".to_owned(),
                status: "Up 18 days".to_owned(),
            }]
        );
        assert_eq!(inventory.lvm_physical_volumes.len(), 1);
        assert_eq!(inventory.lvm_physical_volumes[0].device, "/dev/vdb");
        assert_eq!(inventory.lvm_volume_groups[0].name, "vg-data");
        assert_eq!(inventory.lvm_logical_volumes[0].name, "data");
        assert_eq!(inventory.lvm_logical_volumes[0].attributes, "-wi-a-----");
        assert_eq!(
            inventory.luks_volumes,
            vec![LuksVolume {
                name: "luks-backup".to_owned(),
                kind: "crypt".to_owned(),
                filesystem: "LVM2_member".to_owned(),
                size: 274_877_906_944,
                mountpoint: String::new(),
            }]
        );
        assert_eq!(
            inventory.compose_projects,
            vec![ComposeProject {
                name: "edge-stack".to_owned(),
                status: "running(2)".to_owned(),
                config_files: "/srv/edge/compose.yaml".to_owned(),
            }]
        );
        assert_eq!(
            inventory.network_backends,
            vec!["netplan|/etc/netplan/00-installer-config.yaml"]
        );
        assert_eq!(inventory.network_vlans.len(), 1);
        assert_eq!(
            inventory.network_vlans[0],
            NetworkVlan {
                interface: "eth0.120".to_owned(),
                parent: "eth0".to_owned(),
                vlan_id: 120,
            }
        );
        assert_eq!(inventory.network_interfaces.len(), 4);
        let eth0 = inventory
            .network_interfaces
            .iter()
            .find(|interface| interface.name == "eth0")
            .expect("eth0");
        assert_eq!(eth0.state, "UP");
        assert_eq!(eth0.mac_address.as_deref(), Some("52:54:00:12:34:56"));
        assert_eq!(eth0.mtu, Some(1500));
        assert_eq!(eth0.addresses, vec!["10.0.12.8/24", "fd00:12::8/64"]);
        assert_eq!(eth0.gateway.as_deref(), Some("10.0.12.1"));
        assert_eq!(eth0.dns_servers, vec!["10.0.12.2", "1.1.1.1"]);
        assert_eq!(eth0.backend.as_deref(), Some("netplan"));
        assert_eq!(
            eth0.config_file.as_deref(),
            Some("/etc/netplan/00-installer-config.yaml")
        );
        let eth1 = inventory
            .network_interfaces
            .iter()
            .find(|interface| interface.name == "eth1")
            .expect("eth1");
        assert_eq!(eth1.backend.as_deref(), Some("NetworkManager"));
        assert_eq!(eth1.profile.as_deref(), Some("lan-uplink"));
        assert_eq!(eth1.dhcp, Some(true));
        let vlan = inventory
            .network_interfaces
            .iter()
            .find(|interface| interface.name == "eth0.120")
            .expect("VLAN interface");
        assert_eq!(vlan.parent.as_deref(), Some("eth0"));
        assert_eq!(vlan.vlan_id, Some(120));
        assert!(
            inventory
                .network_interfaces
                .iter()
                .any(|interface| { interface.name == "lo" && interface.backend.is_none() })
        );
        assert_eq!(
            inventory.threads,
            vec![
                ThreadInfo {
                    pid: 1201,
                    parent_pid: 1,
                    tid: 1201,
                    cpu: "12.5".to_owned(),
                    state: "Sl".to_owned(),
                    command: "nginx".to_owned(),
                },
                ThreadInfo {
                    pid: 1201,
                    parent_pid: 1,
                    tid: 1208,
                    cpu: "2.0".to_owned(),
                    state: "Sl".to_owned(),
                    command: "nginx worker".to_owned(),
                },
            ]
        );
        assert_eq!(
            inventory.mounts,
            vec![
                MountInfo {
                    source: "/dev/vda1".to_owned(),
                    fs_type: "ext4".to_owned(),
                    target: "/".to_owned(),
                    size: Some(107_374_182_400),
                    used: Some(42_949_672_960),
                    available: Some(64_424_509_440),
                    usage_percent: Some(40),
                    read_only: false,
                    inodes: Some(6_553_600),
                    inodes_used: Some(655_360),
                    inodes_percent: Some(10),
                },
                MountInfo {
                    source: "/dev/vdb1".to_owned(),
                    fs_type: "ext4".to_owned(),
                    target: "/mnt/data".to_owned(),
                    size: Some(214_748_364_800),
                    used: Some(10_737_418_240),
                    available: Some(204_010_946_560),
                    usage_percent: Some(5),
                    read_only: true,
                    inodes: Some(13_107_200),
                    inodes_used: Some(65_536),
                    inodes_percent: Some(1),
                },
            ]
        );
        assert_eq!(
            inventory.swap_devices,
            vec![SwapDevice {
                path: "/swapfile".to_owned(),
                kind: "file".to_owned(),
                size: 2_147_483_648,
                used: 536_870_912,
            }]
        );
        assert_eq!(inventory.recent_logs.len(), 3);
        assert!(!inventory.recent_logs[0].contains("supersecret"));
        assert!(!inventory.recent_logs[0].contains("abc"));
        assert!(!inventory.recent_logs[0].contains("xyz"));
        assert!(inventory.recent_logs[0].contains("password=[REDACTED]"));
        assert!(inventory.recent_logs[0].contains("token=[REDACTED]"));
        assert!(!inventory.recent_logs[1].contains("topsecret"));
        assert!(inventory.recent_logs[1].contains("deploy:[REDACTED]@example.test"));
        assert!(inventory.recent_logs[2].contains("Started nginx.service"));
    }

    #[test]
    fn system_operations_validate_targets_and_run_exact_commands() {
        let server_runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("server runtime");
        let server = server_runtime.block_on(EmbeddedExecServer::start(rand::rng(), ""));
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let node = runtime
            .create_node_blocking(MachineInput {
                name: Some("Exec Operations".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("orbit".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("exec-password")),
                ..MachineInput::default()
            })
            .expect("create node");
        let node_id = node.id.to_string();
        let probe = runtime.probe_host_key_blocking(&node_id).expect("probe");
        runtime
            .trust_host_key_blocking(&node_id, &probe)
            .expect("trust");

        let result = runtime
            .system_operation_blocking(
                &node_id,
                SystemOperation::RestartService {
                    unit: "nginx.service".to_owned(),
                },
            )
            .expect("restart service");
        assert!(result.contains("重启服务 nginx.service"));
        runtime
            .system_operation_blocking(
                &node_id,
                SystemOperation::StartContainer {
                    name: "gateway-proxy".to_owned(),
                },
            )
            .expect("start container");
        runtime
            .system_operation_blocking(
                &node_id,
                SystemOperation::SignalProcess {
                    pid: 2214,
                    force: false,
                },
            )
            .expect("signal process");
        runtime
            .system_operation_blocking(&node_id, SystemOperation::SetNtp { enabled: true })
            .expect("enable ntp");
        runtime
            .system_operation_blocking(
                &node_id,
                SystemOperation::UnmountFilesystem {
                    target: "/mnt/data".to_owned(),
                },
            )
            .expect("unmount data");
        runtime
            .system_operation_blocking(
                &node_id,
                SystemOperation::SwapOff {
                    device: "/swapfile".to_owned(),
                },
            )
            .expect("swap off");
        let commands = server.commands.lock().expect("commands").clone();
        assert_eq!(
            commands,
            vec![
                "systemctl restart nginx.service",
                "docker start gateway-proxy",
                "kill -TERM 2214",
                "timedatectl set-ntp true",
                "umount '/mnt/data'",
                "swapoff '/swapfile'"
            ]
        );

        let error = runtime
            .system_operation_blocking(
                &node_id,
                SystemOperation::RestartService {
                    unit: "nginx.service;rm".to_owned(),
                },
            )
            .expect_err("invalid unit");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        let error = runtime
            .system_operation_blocking(
                &node_id,
                SystemOperation::SignalProcess {
                    pid: 1,
                    force: true,
                },
            )
            .expect_err("invalid pid");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        let error = runtime
            .system_operation_blocking(
                &node_id,
                SystemOperation::StopContainer {
                    name: "../escape".to_owned(),
                },
            )
            .expect_err("invalid container");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        let error = runtime
            .system_operation_blocking(
                &node_id,
                SystemOperation::UnmountFilesystem {
                    target: "/".to_owned(),
                },
            )
            .expect_err("protect root mount");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        let error = runtime
            .system_operation_blocking(
                &node_id,
                SystemOperation::UnmountFilesystem {
                    target: "/mnt/../etc".to_owned(),
                },
            )
            .expect_err("reject traversal");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        let error = runtime
            .system_operation_blocking(
                &node_id,
                SystemOperation::SwapOff {
                    device: "relative-swap".to_owned(),
                },
            )
            .expect_err("reject relative swap");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        assert_eq!(server.commands.lock().expect("commands").len(), 6);
    }

    #[test]
    fn parses_detail_sections_and_skips_malformed_lines() {
        let inventory = parse_inventory(
            "IPS=10.0.0.2 10.0.0.3,10.0.0.2\n\
             DNS=1.1.1.1,8.8.8.8,1.1.1.1\nSWAPTOTAL=bad\nNTP=maybe\n\
             LISTEN_BEGIN\n0.0.0.0:22\nnot-a-port\n[::1]:8080\n0.0.0.0:22\nLISTEN_END\n\
             ROUTE_BEGIN\ndefault via 192.168.1.1 dev eth0\nROUTE_END\n\
             PROC_BEGIN\n12 1.0 2.0 sshd\nbad line\nPROC_END\n\
             DOCKER_BEGIN\nweb|nginx:latest|Up 1 hour\nbroken\nDOCKER_END\n",
        );
        assert_eq!(inventory.ip_addresses, vec!["10.0.0.2", "10.0.0.3"]);
        assert_eq!(inventory.dns_servers, vec!["1.1.1.1", "8.8.8.8"]);
        assert_eq!(
            inventory.routes,
            vec![RouteInfo {
                destination: "default".to_owned(),
                gateway: Some("192.168.1.1".to_owned()),
                interface: Some("eth0".to_owned()),
            }]
        );
        assert_eq!(inventory.swap_total, None);
        assert_eq!(inventory.ntp_synchronized, None);
        assert_eq!(
            inventory.listening_ports,
            vec![
                ListeningPort {
                    address: "0.0.0.0".to_owned(),
                    port: 22,
                },
                ListeningPort {
                    address: "[::1]".to_owned(),
                    port: 8080,
                },
            ]
        );
        assert_eq!(
            inventory.processes,
            vec![ProcessInfo {
                pid: 12,
                cpu: "1.0".to_owned(),
                memory: "2.0".to_owned(),
                command: "sshd".to_owned(),
            }]
        );
        assert_eq!(
            inventory.containers,
            vec![ContainerInfo {
                name: "web".to_owned(),
                image: "nginx:latest".to_owned(),
                status: "Up 1 hour".to_owned(),
            }]
        );
    }

    #[test]
    fn parses_partial_inventory_without_panicking() {
        let inventory = parse_inventory("HOST=only-host\nLOAD=bad\nMEMTOTAL=abc\n");
        assert_eq!(inventory.hostname, "only-host");
        assert_eq!(inventory.os, "");
        assert_eq!(inventory.load_average, None);
        assert_eq!(inventory.memory_total, None);

        let without_available = parse_inventory("MEMTOTAL=8589934592\n");
        assert_eq!(without_available.memory_total, Some(8_589_934_592));
        assert_eq!(without_available.memory_used(), None);
    }

    #[test]
    fn redacts_spaced_assignments_and_keeps_url_boundaries() {
        let redacted = redact_sensitive_log_line("password = super-secret");
        assert!(!redacted.contains("super-secret"));
        assert!(redacted.contains("password = [REDACTED]"));

        let redacted = redact_sensitive_log_line("Authorization: Bearer abc.def.ghi");
        assert!(!redacted.contains("abc.def.ghi"));
        assert!(redacted.contains("Authorization: [REDACTED]"));

        let redacted = redact_sensitive_log_line("token: refresh_token_value");
        assert!(!redacted.contains("refresh_token_value"));

        let redacted =
            redact_sensitive_log_line("fetch https://user:pass@example.com/a and mention @someone");
        assert!(!redacted.contains("pass"));
        assert!(redacted.contains("and mention @someone"));
    }

    #[test]
    fn parses_mounts_services_connections_and_quotes_paths() {
        let inventory = parse_inventory(
            "DF_BEGIN\n\
             /dev/sdb1|ext4|2048|1024|1024|50%|/mnt/team\\040share|ro\n\
             broken\n\
             /dev/sdb1|ext4|2048|1024|1024|50%|/mnt/team\\040share|ro\n\
             DF_END\n\
             INODE_BEGIN\n/dev/sdb1|100|20|80|20%|/mnt/team\\040share\nINODE_END\n\
             SWAPS_BEGIN\n/dev/sda2|partition|512|128|-3\nbroken\nSWAPS_END\n\
             SERVICES_BEGIN\nssh.service loaded active running OpenBSD Secure Shell server\n\
             not-a-service loaded active running Ignored\nSERVICES_END\n\
             CONN_BEGIN\ntcp|ESTAB|127.0.0.1:22|127.0.0.1:50000|users:((\"sshd\",pid=1,fd=1))\n\
             broken\nCONN_END\n",
        );
        assert_eq!(inventory.mounts.len(), 1);
        let mount = &inventory.mounts[0];
        assert_eq!(mount.target, "/mnt/team share");
        assert!(mount.read_only);
        assert_eq!(mount.inodes, Some(100));
        assert_eq!(mount.inodes_used, Some(20));
        assert_eq!(mount.inodes_percent, Some(20));
        assert_eq!(
            inventory.swap_devices,
            vec![SwapDevice {
                path: "/dev/sda2".to_owned(),
                kind: "partition".to_owned(),
                size: 512 * 1024,
                used: 128 * 1024,
            }]
        );
        assert_eq!(inventory.services.len(), 1);
        assert_eq!(inventory.services[0].unit, "ssh.service");
        assert_eq!(
            inventory.services[0].description,
            "OpenBSD Secure Shell server"
        );
        assert_eq!(inventory.connections.len(), 1);
        assert_eq!(inventory.connections[0].peer, "127.0.0.1:50000");

        let command = SystemOperation::UnmountFilesystem {
            target: "/mnt/team's share".to_owned(),
        }
        .command()
        .expect("quoted unmount");
        assert_eq!(command, "umount '/mnt/team'\\''s share'");
        assert!(
            SystemOperation::UnmountFilesystem {
                target: "/boot".to_owned(),
            }
            .command()
            .is_err()
        );
        assert!(
            SystemOperation::UnmountFilesystem {
                target: "/mnt/bad\npath".to_owned(),
            }
            .command()
            .is_err()
        );
    }

    #[test]
    fn rejects_invalid_systemd_unit_names() {
        assert!(validate_systemd_unit("nginx.service").is_ok());
        assert!(validate_systemd_unit("-x.service").is_err());
        assert!(validate_systemd_unit(".service").is_err());
        assert!(validate_systemd_unit("nginx").is_err());
        assert!(validate_systemd_unit("nginx.service; rm").is_err());
    }

    #[test]
    fn controlled_storage_compose_mount_and_timezone_commands_are_validated() {
        assert_eq!(
            SystemOperation::ActivateLvm {
                volume_group: "vg-data".to_owned(),
                logical_volume: "data".to_owned(),
            }
            .command()
            .expect("activate LVM"),
            "lvchange -ay vg-data/data"
        );
        assert_eq!(
            SystemOperation::DeactivateLvm {
                volume_group: "vg-data".to_owned(),
                logical_volume: "data".to_owned(),
            }
            .command()
            .expect("deactivate LVM"),
            "lvchange -an vg-data/data"
        );
        assert_eq!(
            SystemOperation::CloseLuks {
                name: "luks-backup".to_owned(),
            }
            .command()
            .expect("close LUKS"),
            "cryptsetup close luks-backup"
        );
        assert_eq!(
            SystemOperation::MountFilesystem {
                source: "/dev/sdb1".to_owned(),
                target: "/mnt/data".to_owned(),
                filesystem: Some("ext4".to_owned()),
            }
            .command()
            .expect("mount"),
            "mount -t ext4 '/dev/sdb1' '/mnt/data'"
        );
        assert_eq!(
            SystemOperation::StartCompose {
                project: "edge-stack".to_owned(),
                config_files: "/srv/edge/compose.yaml,/srv/edge/prod.yaml".to_owned(),
            }
            .command()
            .expect("compose up"),
            "docker compose -f '/srv/edge/compose.yaml' -f '/srv/edge/prod.yaml' -p edge-stack up -d"
        );
        assert_eq!(
            SystemOperation::StopCompose {
                project: "edge-stack".to_owned(),
            }
            .command()
            .expect("compose stop"),
            "docker compose -p edge-stack stop"
        );
        assert_eq!(
            SystemOperation::RestartCompose {
                project: "edge-stack".to_owned(),
            }
            .command()
            .expect("compose restart"),
            "docker compose -p edge-stack restart"
        );
        assert_eq!(
            SystemOperation::SetTimezone {
                timezone: "Asia/Shanghai".to_owned(),
            }
            .command()
            .expect("timezone"),
            "timedatectl set-timezone Asia/Shanghai"
        );

        assert!(
            SystemOperation::CloseLuks {
                name: "../root".to_owned(),
            }
            .command()
            .is_err()
        );
        assert!(
            SystemOperation::StartCompose {
                project: "bad;project".to_owned(),
                config_files: "/srv/edge/compose.yaml".to_owned(),
            }
            .command()
            .is_err()
        );
        assert!(
            SystemOperation::StartCompose {
                project: "edge-stack".to_owned(),
                config_files: "relative-compose.yaml".to_owned(),
            }
            .command()
            .is_err()
        );
        assert!(
            SystemOperation::MountFilesystem {
                source: "relative-device".to_owned(),
                target: "/mnt/data".to_owned(),
                filesystem: None,
            }
            .command()
            .is_err()
        );
        assert!(
            SystemOperation::SetTimezone {
                timezone: "../etc/passwd".to_owned(),
            }
            .command()
            .is_err()
        );
    }

    #[test]
    fn network_apply_plans_validate_inputs_and_build_transactional_scripts() {
        let netplan = NetworkApplyPlan {
            backend: NetworkConfigBackend::Netplan,
            interface: "eth0".to_owned(),
            connection_name: None,
            address: NetworkAddressConfig::Static {
                addresses: vec!["10.0.20.8/24".to_owned()],
                gateway: Some("10.0.20.1".to_owned()),
                dns_servers: vec!["1.1.1.1".to_owned(), "2606:4700:4700::1111".to_owned()],
            },
        };
        let script = SystemOperation::ApplyNetworkConfig(netplan)
            .command()
            .expect("netplan script");
        assert_posix_shell_syntax(&script);
        assert!(script.contains("id -u"));
        assert!(script.contains("NETWORK_ROOT_REQUIRED"));
        assert!(script.contains("mktemp -d"));
        assert!(script.contains("sleep 90"));
        assert!(script.contains("NETWORK_CONFIG_CONFLICT"));
        assert!(script.contains("/etc/netplan/90-orbitdesk-eth0.yaml"));
        assert!(script.contains("netplan generate"));
        assert!(script.contains("netplan apply"));
        assert!(script.contains("10.0.20.8/24"));
        assert!(script.contains("via: 10.0.20.1"));
        assert!(script.contains("rollback=disarmed"));

        let network_manager = NetworkApplyPlan {
            backend: NetworkConfigBackend::NetworkManager,
            interface: "eth1".to_owned(),
            connection_name: Some("corp uplink".to_owned()),
            address: NetworkAddressConfig::Static {
                addresses: vec!["172.16.1.9/24".to_owned()],
                gateway: Some("172.16.1.1".to_owned()),
                dns_servers: vec!["9.9.9.9".to_owned()],
            },
        };
        let script = SystemOperation::ApplyNetworkConfig(network_manager)
            .command()
            .expect("NetworkManager script");
        assert_posix_shell_syntax(&script);
        assert!(script.contains("nmcli connection modify 'corp uplink'"));
        assert!(script.contains("ipv4.method manual"));
        assert!(script.contains("old_method=$(cat"));
        assert!(script.contains("nmcli --wait 20 connection up 'corp uplink' ifname 'eth1'"));
        assert!(script.contains("sleep 90"));

        let networkd_dhcp = NetworkApplyPlan {
            backend: NetworkConfigBackend::SystemdNetworkd,
            interface: "ens3".to_owned(),
            connection_name: None,
            address: NetworkAddressConfig::Dhcp,
        };
        let script = SystemOperation::ApplyNetworkConfig(networkd_dhcp)
            .command()
            .expect("networkd script");
        assert_posix_shell_syntax(&script);
        assert!(script.contains("/etc/systemd/network/10-orbitdesk-ens3.network"));
        assert!(script.contains("DHCP=yes"));
        assert!(script.contains("IFACE='ens3'"));
        assert!(script.contains("networkctl reconfigure \"$IFACE\""));

        let invalid = [
            NetworkApplyPlan {
                backend: NetworkConfigBackend::Netplan,
                interface: "lo".to_owned(),
                connection_name: None,
                address: NetworkAddressConfig::Dhcp,
            },
            NetworkApplyPlan {
                backend: NetworkConfigBackend::Netplan,
                interface: "eth0;rm".to_owned(),
                connection_name: None,
                address: NetworkAddressConfig::Dhcp,
            },
            NetworkApplyPlan {
                backend: NetworkConfigBackend::NetworkManager,
                interface: "eth0".to_owned(),
                connection_name: Some("--help".to_owned()),
                address: NetworkAddressConfig::Dhcp,
            },
            NetworkApplyPlan {
                backend: NetworkConfigBackend::Netplan,
                interface: "eth0".to_owned(),
                connection_name: Some("unexpected".to_owned()),
                address: NetworkAddressConfig::Dhcp,
            },
            NetworkApplyPlan {
                backend: NetworkConfigBackend::Netplan,
                interface: "eth0".to_owned(),
                connection_name: None,
                address: NetworkAddressConfig::Static {
                    addresses: vec!["127.0.0.1/24".to_owned()],
                    gateway: None,
                    dns_servers: Vec::new(),
                },
            },
            NetworkApplyPlan {
                backend: NetworkConfigBackend::Netplan,
                interface: "eth0".to_owned(),
                connection_name: None,
                address: NetworkAddressConfig::Static {
                    addresses: vec!["10.0.0.2/24".to_owned(), "fd00::2/64".to_owned()],
                    gateway: None,
                    dns_servers: Vec::new(),
                },
            },
            NetworkApplyPlan {
                backend: NetworkConfigBackend::Netplan,
                interface: "eth0".to_owned(),
                connection_name: None,
                address: NetworkAddressConfig::Static {
                    addresses: vec!["10.0.0.2/24".to_owned()],
                    gateway: Some("fd00::1".to_owned()),
                    dns_servers: Vec::new(),
                },
            },
            NetworkApplyPlan {
                backend: NetworkConfigBackend::Netplan,
                interface: "eth0".to_owned(),
                connection_name: None,
                address: NetworkAddressConfig::Static {
                    addresses: vec!["10.0.0.2/24".to_owned()],
                    gateway: None,
                    dns_servers: vec!["not-an-ip".to_owned()],
                },
            },
        ];
        for plan in invalid {
            assert!(SystemOperation::ApplyNetworkConfig(plan).command().is_err());
        }
    }

    #[test]
    fn network_inventory_maps_networkd_managed_files_and_skips_unsafe_paths() {
        let output = concat!(
            "HOST=networkd-node\n",
            "NETCFG_BEGIN\nsystemd-networkd|networkctl 已启用\nNETCFG_END\n",
            "IFACE_BEGIN\nens3|UP|52:54:00:01:02:03|1500\nIFACE_END\n",
            "IFACE_ADDR_BEGIN\nens3|4|10.0.0.2/24\nIFACE_ADDR_END\n",
            "NETWORKD_BEGIN\nens3\nNETWORKD_END\n",
            "NETWORKD_MAP_BEGIN\n",
            "ens3|/etc/systemd/network/10-orbitdesk-ens3.network\n",
            "ens3|/etc/systemd/network/../escape.network\n",
            "ens3|/usr/lib/systemd/network/default.network\n",
            "NETWORKD_MAP_END\n",
        );
        let inventory = parse_inventory(output);
        assert_eq!(inventory.network_interfaces.len(), 1);
        let interface = &inventory.network_interfaces[0];
        assert_eq!(interface.name, "ens3");
        assert_eq!(interface.backend.as_deref(), Some("systemd-networkd"));
        assert_eq!(
            interface.config_file.as_deref(),
            Some("/etc/systemd/network/10-orbitdesk-ens3.network")
        );
        assert_eq!(interface.addresses, vec!["10.0.0.2/24"]);
    }

    #[cfg(unix)]
    fn assert_posix_shell_syntax(script: &str) {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("network-apply.sh");
        fs::write(&path, script).expect("write script");
        let status = std::process::Command::new("sh")
            .arg("-n")
            .arg(&path)
            .status()
            .expect("run sh -n");
        assert!(
            status.success(),
            "generated shell script has invalid syntax"
        );
        if let Some(rollback) = script
            .split_once("cat > \"$ROLLBACK_SCRIPT\" <<'ORBITDESK_ROLLBACK'\n")
            .and_then(|(_, rest)| rest.split_once("\nORBITDESK_ROLLBACK"))
            .map(|(body, _)| body)
        {
            let rollback_path = temp.path().join("network-rollback.sh");
            fs::write(&rollback_path, rollback).expect("write rollback");
            let status = std::process::Command::new("sh")
                .arg("-n")
                .arg(&rollback_path)
                .status()
                .expect("run rollback sh -n");
            assert!(
                status.success(),
                "generated rollback script has invalid syntax"
            );
        }
    }

    #[cfg(not(unix))]
    fn assert_posix_shell_syntax(_script: &str) {}

    fn monitor_inventory(
        captured_at_unix: u64,
        cpu_total_ticks: u64,
        cpu_idle_ticks: u64,
        memory_used: u64,
        disk_used: u64,
        network_rx_bytes: u64,
        network_tx_bytes: u64,
    ) -> SystemInventory {
        SystemInventory {
            hostname: "edge-monitor".to_owned(),
            captured_at_unix: Some(captured_at_unix),
            cpu_cores: Some(4),
            cpu_total_ticks: Some(cpu_total_ticks),
            cpu_idle_ticks: Some(cpu_idle_ticks),
            load_average: Some((2.0, 1.5, 1.0)),
            memory_total: Some(1_000),
            memory_available: Some(1_000 - memory_used),
            disk_total: Some(1_000),
            disk_used: Some(disk_used),
            network_rx_bytes: Some(network_rx_bytes),
            network_tx_bytes: Some(network_tx_bytes),
            ..SystemInventory::default()
        }
    }

    #[test]
    fn system_monitor_history_persists_rates_alerts_thresholds_and_clear() {
        let temp = tempfile::tempdir().expect("tempdir");
        let paths = RuntimePaths::for_data_dir(temp.path());
        let runtime = NativeRuntime::open(paths.clone()).expect("runtime");
        let node_id = "machine_monitor";
        let first = runtime
            .system_monitor_record_blocking(
                node_id,
                &monitor_inventory(1_000, 1_000, 800, 900, 500, 1_000, 500),
            )
            .expect("first sample");
        assert_eq!(first.samples.len(), 1);
        assert_eq!(first.samples[0].cpu_usage_percent, Some(50));
        assert_eq!(first.samples[0].memory_percent, Some(90));
        assert_eq!(first.alerts.len(), 1);
        assert_eq!(first.alerts[0].kind, SystemAlertKind::Memory);
        assert_eq!(first.alerts[0].level, SystemAlertLevel::Warning);

        let second = runtime
            .system_monitor_record_blocking(
                node_id,
                &monitor_inventory(1_005, 2_000, 1_400, 960, 900, 2_000, 1_500),
            )
            .expect("second sample");
        assert_eq!(second.samples.len(), 2);
        let latest = second.samples.last().expect("latest");
        assert_eq!(latest.cpu_usage_percent, Some(40));
        assert_eq!(latest.network_rx_rate, Some(200));
        assert_eq!(latest.network_tx_rate, Some(200));
        assert_eq!(second.alerts.len(), 2);
        assert!(second.alerts.iter().any(|alert| {
            alert.kind == SystemAlertKind::Memory && alert.level == SystemAlertLevel::Critical
        }));
        assert!(second.alerts.iter().any(|alert| {
            alert.kind == SystemAlertKind::Disk && alert.level == SystemAlertLevel::Warning
        }));

        let overview = runtime
            .system_monitor_overview_blocking()
            .expect("overview");
        assert_eq!(overview.hosts.len(), 1);
        assert_eq!(overview.hosts[0].sample_count, 2);
        assert_eq!(overview.active_alert_count, 2);

        drop(runtime);
        let reopened = NativeRuntime::open(paths.clone()).expect("reopen");
        let persisted = reopened
            .system_monitor_snapshot_blocking(node_id)
            .expect("persisted snapshot");
        assert_eq!(persisted.samples, second.samples);
        assert_eq!(persisted.alerts, second.alerts);

        reopened
            .set_system_alert_thresholds_blocking(SystemAlertThresholds {
                cpu_percent: 95,
                memory_percent: 99,
                disk_percent: 95,
            })
            .expect("thresholds");
        let quiet = reopened
            .system_monitor_snapshot_blocking(node_id)
            .expect("quiet snapshot");
        assert!(quiet.alerts.is_empty());
        assert_eq!(
            reopened
                .system_monitor_overview_blocking()
                .expect("quiet overview")
                .active_alert_count,
            0
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let history_path = paths.data_dir.join("system-monitor").join("history.json");
            assert_eq!(
                fs::metadata(&history_path)
                    .expect("history metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(history_path.parent().expect("history directory"))
                    .expect("directory metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }

        reopened
            .system_monitor_clear_blocking(Some(node_id))
            .expect("clear node");
        assert!(
            reopened
                .system_monitor_snapshot_blocking(node_id)
                .expect("cleared")
                .samples
                .is_empty()
        );
        assert!(
            reopened
                .system_monitor_overview_blocking()
                .expect("cleared overview")
                .hosts
                .is_empty()
        );
    }

    #[test]
    fn system_monitor_history_is_bounded_and_rejects_corrupt_or_symlink_files() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp
            .path()
            .join(SYSTEM_MONITOR_DIRECTORY)
            .join(SYSTEM_MONITOR_FILE_NAME);
        let samples = (0..(SYSTEM_MONITOR_MAX_SAMPLES + 24))
            .map(|index| SystemMetricSample {
                captured_at_unix: index as u64 + 1,
                cpu_load_1m: Some(0.5),
                cpu_usage_percent: Some(20),
                memory_used: Some(50),
                memory_total: Some(100),
                memory_percent: Some(50),
                disk_used: Some(40),
                disk_total: Some(100),
                disk_percent: Some(40),
                network_rx_bytes: Some(index as u64),
                network_tx_bytes: Some(index as u64),
                network_rx_rate: Some(1),
                network_tx_rate: Some(1),
                cpu_total_ticks: Some(index as u64),
                cpu_idle_ticks: Some(index as u64),
            })
            .collect::<Vec<_>>();
        let mut document = SystemMonitorDocument::default();
        document.hosts.insert(
            "machine_bounded".to_owned(),
            SystemMonitorHostState {
                hostname: "bounded".to_owned(),
                last_seen_unix: samples.len() as u64,
                samples,
            },
        );
        write_system_monitor_document(&path, &document).expect("write bounded");
        let loaded = load_system_monitor_document(&path).expect("load bounded");
        assert_eq!(
            loaded.hosts["machine_bounded"].samples.len(),
            SYSTEM_MONITOR_MAX_SAMPLES
        );
        assert_eq!(
            loaded.hosts["machine_bounded"].samples[0].captured_at_unix,
            25
        );

        fs::write(&path, b"{not-json").expect("corrupt file");
        assert!(matches!(
            load_system_monitor_document(&path),
            Err(RuntimeError::InvalidArgument(_))
        ));

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let target = temp.path().join("target.json");
            fs::write(&target, b"{}").expect("target");
            fs::remove_file(&path).expect("remove corrupt");
            symlink(&target, &path).expect("symlink");
            assert!(matches!(
                load_system_monitor_document(&path),
                Err(RuntimeError::InvalidPath { .. })
            ));
        }
    }

    fn compose_test_snapshot(
        id: &str,
        captured_at_unix: u64,
        config_content: &str,
        image: &str,
        running: bool,
        include_worker: bool,
        include_missing_service: bool,
    ) -> StoredComposeSnapshot {
        let bytes = config_content.as_bytes().to_vec();
        let path = "/srv/edge/compose.yaml".to_owned();
        let file_summary = ComposeSnapshotFileSummary {
            path: path.clone(),
            size: bytes.len(),
            sha256: sha256_hex(&bytes),
        };
        let mut services = vec![ComposeServiceSnapshot {
            name: "web".to_owned(),
            declared: true,
            configured_image: Some(image.to_owned()),
            containers: vec![ComposeContainerSnapshot {
                name: "edge-web-1".to_owned(),
                service: "web".to_owned(),
                image: image.to_owned(),
                status: if running {
                    "Up 2 hours".to_owned()
                } else {
                    "Exited (0) 5 minutes ago".to_owned()
                },
                running,
            }],
        }];
        if include_worker {
            services.push(ComposeServiceSnapshot {
                name: "worker".to_owned(),
                declared: true,
                configured_image: Some("queue:1.5".to_owned()),
                containers: vec![ComposeContainerSnapshot {
                    name: "edge-worker-1".to_owned(),
                    service: "worker".to_owned(),
                    image: "queue:1.5".to_owned(),
                    status: "Up 1 minute".to_owned(),
                    running: true,
                }],
            });
        }
        if include_missing_service {
            services.push(ComposeServiceSnapshot {
                name: "scheduler".to_owned(),
                declared: true,
                configured_image: Some("scheduler:2.0".to_owned()),
                containers: Vec::new(),
            });
        }
        let running_count = services
            .iter()
            .flat_map(|service| &service.containers)
            .filter(|container| container.running)
            .count();
        StoredComposeSnapshot {
            schema_version: COMPOSE_SNAPSHOT_SCHEMA_VERSION,
            summary: ComposeSnapshotSummary {
                id: id.to_owned(),
                machine_id: "machine_compose".to_owned(),
                project: "edge-stack".to_owned(),
                captured_at_unix,
                reason: ComposeSnapshotReason::Manual,
                project_status: if running_count > 0 {
                    format!("running({running_count})")
                } else {
                    "stopped".to_owned()
                },
                config_files: vec![file_summary],
                services,
                total_config_bytes: bytes.len(),
            },
            files: vec![StoredComposeConfigFile {
                path,
                size: bytes.len(),
                sha256: sha256_hex(&bytes),
                content_hex: hex_encode(&bytes),
            }],
        }
    }

    #[test]
    fn compose_snapshots_persist_privately_differ_and_enforce_retention() {
        let temp = tempfile::tempdir().expect("tempdir");
        let data_dir = temp.path();
        let base = compose_test_snapshot(
            "snap-base",
            1_700_000_000,
            "services:\n  web:\n    image: nginx:1.27\n",
            "nginx:1.27",
            false,
            false,
            false,
        );
        write_compose_snapshot_preserving(data_dir, "machine_compose", "edge-stack", &base, &[])
            .expect("write base");
        let directory = compose_snapshot_directory(data_dir, "machine_compose", "edge-stack");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&directory)
                    .expect("directory metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(directory.join("snap-base.json"))
                    .expect("snapshot metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        let loaded = load_compose_snapshot(data_dir, "machine_compose", "edge-stack", "snap-base")
            .expect("load base");
        assert_eq!(loaded.files, base.files);
        assert_eq!(
            list_compose_snapshots(data_dir, "machine_compose", "edge-stack")
                .unwrap()
                .len(),
            1
        );

        let target = compose_test_snapshot(
            "snap-target",
            1_700_000_100,
            "services:\n  web:\n    image: nginx:1.28\n  worker:\n    image: queue:1.5\n",
            "nginx:1.28",
            true,
            true,
            false,
        );
        let diff = diff_compose_snapshots(&base, &target, Some("snap-target".to_owned()))
            .expect("compose diff");
        assert!(diff.has_changes());
        assert_eq!(diff.config_changes.len(), 1);
        assert_eq!(diff.config_changes[0].kind, ComposeFileChangeKind::Modified);
        assert_eq!(diff.config_changes[0].added_lines, 3);
        assert_eq!(diff.config_changes[0].removed_lines, 1);
        assert_eq!(diff.services_added, vec!["worker"]);
        assert!(diff.services_removed.is_empty());
        assert_eq!(diff.service_changes.len(), 1);
        assert_eq!(diff.service_changes[0].service, "web");
        assert_eq!(
            diff.service_changes[0].configured_image_before.as_deref(),
            Some("nginx:1.27")
        );
        assert_eq!(
            diff.service_changes[0].configured_image_after.as_deref(),
            Some("nginx:1.28")
        );
        assert!(!diff.service_changes[0].running_before);
        assert!(diff.service_changes[0].running_after);

        for index in 0..14_u64 {
            let snapshot = compose_test_snapshot(
                &format!("snap-{}", 1_700_001_000 + index),
                1_700_001_000 + index,
                &format!("services:\n  web:\n    image: nginx:1.{}\n", 28 + index),
                &format!("nginx:1.{}", 28 + index),
                true,
                false,
                false,
            );
            write_compose_snapshot_preserving(
                data_dir,
                "machine_compose",
                "edge-stack",
                &snapshot,
                &[],
            )
            .expect("write retained");
        }
        let snapshots = list_compose_snapshots(data_dir, "machine_compose", "edge-stack")
            .expect("list retained");
        assert_eq!(snapshots.len(), MAX_COMPOSE_SNAPSHOTS_PER_PROJECT);
        assert_eq!(snapshots[0].id, "snap-1700001013");
        assert!(!directory.join("snap-1700001000.json").exists());
        assert!(!directory.join("snap-1700001001.json").exists());

        let tampered = directory.join("snap-tampered.json");
        let mut tampered_value: serde_json::Value =
            serde_json::from_slice(&fs::read(directory.join("snap-1700001003.json")).unwrap())
                .expect("snapshot json");
        tampered_value["summary"]["id"] = serde_json::Value::String("snap-tampered".to_owned());
        let content = tampered_value["files"][0]["content_hex"]
            .as_str()
            .expect("content hex")
            .to_owned();
        let replacement = if content.starts_with('0') { '1' } else { '0' };
        tampered_value["files"][0]["content_hex"] =
            serde_json::Value::String(format!("{replacement}{}", &content[1..]));
        fs::write(
            &tampered,
            serde_json::to_vec(&tampered_value).expect("encode tampered"),
        )
        .expect("write tampered");
        assert!(matches!(
            load_compose_snapshot(data_dir, "machine_compose", "edge-stack", "snap-tampered"),
            Err(RuntimeError::InvalidArgument(_))
        ));
        assert!(
            write_compose_snapshot_preserving(
                data_dir,
                "machine_compose",
                "edge-stack",
                &compose_test_snapshot(
                    "../escape",
                    1_700_002_000,
                    "services: {}\n",
                    "nginx:1.28",
                    true,
                    false,
                    false,
                ),
                &[],
            )
            .is_err()
        );
    }

    #[test]
    fn compose_state_parser_and_scripts_validate_services_and_reconcile_actions() {
        let json = r#"{"services":{"web":{"image":"nginx:1.27"},"worker":{"image":"queue:1.4"}}}"#;
        let output = format!(
            "COMPOSE_SERVICES_BEGIN\nweb\nworker\nCOMPOSE_SERVICES_END\nCOMPOSE_JSON_BEGIN\n{json}\nCOMPOSE_JSON_END\nCOMPOSE_PS_BEGIN\nedge-web-1|web|nginx:1.27|Up 2 hours\nedge-worker-1|worker|queue:1.4|Exited (0) 5 minutes ago\nCOMPOSE_PS_END\n"
        );
        let (status, services) = parse_compose_state_output(&output).expect("compose state");
        assert_eq!(status, "running(1)");
        assert_eq!(services.len(), 2);
        let web = services
            .iter()
            .find(|service| service.name == "web")
            .expect("web");
        assert!(web.declared);
        assert_eq!(web.configured_image.as_deref(), Some("nginx:1.27"));
        assert!(web.running());
        let worker = services
            .iter()
            .find(|service| service.name == "worker")
            .expect("worker");
        assert_eq!(worker.configured_image.as_deref(), Some("queue:1.4"));
        assert!(!worker.running());

        let files = parse_compose_config_files("/srv/edge/compose.yaml,/srv/edge/prod.yaml")
            .expect("config files");
        let state_script = build_compose_state_script("edge-stack", &files).expect("state script");
        assert_posix_shell_syntax(&state_script);
        assert!(state_script.contains("config --format json"));
        assert!(state_script.contains("com.docker.compose.project=edge-stack"));
        let snapshot = compose_test_snapshot(
            "snap-reconcile",
            1_700_000_000,
            "services:\n  web: {}\n",
            "nginx:1.27",
            false,
            true,
            true,
        );
        let reconcile = build_compose_reconcile_script("edge-stack", &files, &snapshot)
            .expect("reconcile script");
        assert_posix_shell_syntax(&reconcile);
        assert!(reconcile.contains("up -d --remove-orphans"));
        assert!(reconcile.contains("stop 'web'"));
        assert!(reconcile.contains("rm --stop --force 'scheduler'"));

        assert!(parse_compose_config_files("relative.yaml").is_err());
        assert!(parse_compose_config_files("/srv/edge/../escape.yaml").is_err());
        assert!(parse_compose_config_files("/etc/a.yaml,/etc/a.yaml").is_err());
        assert!(parse_compose_config_files("").is_err());
        let too_many = (0..9)
            .map(|index| format!("/srv/edge/{index}.yaml"))
            .collect::<Vec<_>>()
            .join(",");
        assert!(parse_compose_config_files(&too_many).is_err());
        assert!(matches!(
            SystemOperation::RestoreComposeSnapshot {
                project: "edge-stack".to_owned(),
                config_files: "/srv/edge/compose.yaml".to_owned(),
                snapshot_id: "snap-base".to_owned(),
            }
            .validate(),
            Err(RuntimeError::InvalidArgument(_))
        ));
    }

    #[test]
    fn compose_restore_source_requires_matching_paths_and_integrity() {
        let temp = tempfile::tempdir().expect("tempdir");
        let data_dir = temp.path();
        let snapshot = compose_test_snapshot(
            "snap-restore",
            1_700_000_000,
            "services:\n  web: {}\n",
            "nginx:1.27",
            true,
            false,
            false,
        );
        write_compose_snapshot_preserving(
            data_dir,
            "machine_compose",
            "edge-stack",
            &snapshot,
            &[],
        )
        .expect("write snapshot");
        let source = load_compose_restore_source(
            data_dir,
            "machine_compose",
            "edge-stack",
            "/srv/edge/compose.yaml",
            "snap-restore",
        )
        .expect("restore source");
        assert_eq!(source.contents, vec![b"services:\n  web: {}\n".to_vec()]);
        assert_eq!(source.files, vec!["/srv/edge/compose.yaml"]);
        assert!(matches!(
            load_compose_restore_source(
                data_dir,
                "machine_compose",
                "edge-stack",
                "/srv/edge/other.yaml",
                "snap-restore",
            ),
            Err(RuntimeError::InvalidArgument(_))
        ));
        assert!(matches!(
            load_compose_restore_source(
                data_dir,
                "machine_compose",
                "edge-stack",
                "/srv/edge/compose.yaml",
                "../escape",
            ),
            Err(RuntimeError::InvalidArgument(_))
        ));
    }

    #[test]
    fn compose_restore_retention_preserves_pre_restore_and_target_snapshots() {
        let temp = tempfile::tempdir().expect("tempdir");
        let data_dir = temp.path();
        for index in 0..12_u64 {
            let snapshot = compose_test_snapshot(
                &format!("snap-{}", 1_700_000_000 + index),
                1_700_000_000 + index,
                &format!("services:\n  web:\n    image: nginx:1.{}\n", 20 + index),
                &format!("nginx:1.{}", 20 + index),
                true,
                false,
                false,
            );
            write_compose_snapshot_preserving(
                data_dir,
                "machine_compose",
                "edge-stack",
                &snapshot,
                &[],
            )
            .expect("write retained snapshot");
        }
        let mut pre_restore = compose_test_snapshot(
            "snap-pre-restore",
            1_700_000_100,
            "services:\n  web:\n    image: nginx:1.40\n",
            "nginx:1.40",
            true,
            false,
            false,
        );
        pre_restore.summary.reason = ComposeSnapshotReason::PreRestore;
        write_compose_snapshot_preserving(
            data_dir,
            "machine_compose",
            "edge-stack",
            &pre_restore,
            &["snap-1700000000"],
        )
        .expect("write pre-restore snapshot");
        let snapshots = list_compose_snapshots(data_dir, "machine_compose", "edge-stack")
            .expect("list retained snapshots");
        assert_eq!(snapshots.len(), MAX_COMPOSE_SNAPSHOTS_PER_PROJECT);
        let ids = snapshots
            .iter()
            .map(|snapshot| snapshot.id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        assert!(ids.contains("snap-pre-restore"));
        assert!(ids.contains("snap-1700000000"));
        assert!(ids.contains("snap-1700000002"));
        assert!(!ids.contains("snap-1700000001"));
    }
}
