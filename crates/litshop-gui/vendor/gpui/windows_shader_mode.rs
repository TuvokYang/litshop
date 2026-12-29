//! Cargo build scripts are host executables; the shader mode is selected from
//! the *target's* debug-assertions environment and availability of a native
//! Windows host, never the build script's own cfg(debug_assertions).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShaderMode {
    NotWindows,
    RuntimeDebug,
    BuildOptimized,
    RuntimeOptimized,
}
pub(crate) fn select(
    target_os: &str,
    host_windows: bool,
    target_debug_assertions: bool,
) -> ShaderMode {
    if target_os != "windows" {
        ShaderMode::NotWindows
    } else if target_debug_assertions {
        ShaderMode::RuntimeDebug
    } else if host_windows {
        ShaderMode::BuildOptimized
    } else {
        ShaderMode::RuntimeOptimized
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_uses_actual_target_and_profile() {
        for host in [false, true] {
            assert_eq!(select("linux", host, false), ShaderMode::NotWindows);
            assert_eq!(select("windows", host, true), ShaderMode::RuntimeDebug);
        }
        assert_eq!(select("windows", true, false), ShaderMode::BuildOptimized);
        assert_eq!(
            select("windows", false, false),
            ShaderMode::RuntimeOptimized
        );
    }
}
