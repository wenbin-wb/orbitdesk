pub mod browser;
pub mod browser_manager;

pub use browser::{
    BrowserCandidate, BrowserError, Platform, browser_candidates, build_chrome_arguments,
    ensure_profile_directory, find_installed_browser, normalize_browser_url, profile_directory_for,
    remove_profile_directory,
};
pub use browser_manager::{
    BrowserChild, BrowserEvent, BrowserEventHandler, BrowserEventKind, BrowserExit, BrowserFinder,
    BrowserInfo, BrowserManager, BrowserManagerConfig, BrowserManagerDependencies,
    BrowserManagerError, BrowserOpenResult, BrowserProcessInfo, BrowserSummary, MachineResolver,
    ProcessLauncher, SystemProcessLauncher, TUNNEL_PREFIX, TunnelProvider, TunnelStateEvent,
};
