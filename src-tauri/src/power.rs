use std::process::{Child, Command, Stdio};

/// Holds an OS-level power assertion so the laptop stays awake (and networked)
/// even when the user locks the screen.
pub struct PowerGuard {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    child: Option<Child>,
    active: bool,
    prevent_display: bool,
}

impl PowerGuard {
    pub fn new() -> Self {
        Self {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            child: None,
            active: false,
            prevent_display: false,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn enable(&mut self, prevent_system: bool, prevent_display: bool) -> Result<(), String> {
        if !prevent_system && !prevent_display {
            self.disable();
            return Ok(());
        }

        if self.active && self.prevent_display == prevent_display {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            if let Some(child) = self.child.as_mut() {
                if matches!(child.try_wait(), Ok(None)) {
                    return Ok(());
                }
            }
        }

        self.disable();

        #[cfg(target_os = "macos")]
        {
            let mut args: Vec<String> = Vec::new();
            if prevent_system {
                // -i prevents idle sleep; -s prevents system sleep on AC power
                // even when display is off or screen is locked.
                args.push("-i".into());
                args.push("-s".into());
            }
            if prevent_display {
                args.push("-d".into());
            }
            // Tie caffeinate lifetime to our own PID so macOS always cleans up on exit.
            args.push("-w".into());
            args.push(std::process::id().to_string());

            let child = Command::new("/usr/bin/caffeinate")
                .args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("No se pudo iniciar caffeinate: {e}"))?;

            self.child = Some(child);
            self.active = true;
            self.prevent_display = prevent_display;
            Ok(())
        }

        #[cfg(target_os = "linux")]
        {
            let what = if prevent_display {
                "idle:sleep"
            } else {
                "sleep"
            };
            let child = Command::new("systemd-inhibit")
                .args([
                    "--what",
                    what,
                    "--who",
                    "SlackOn",
                    "--why",
                    "Mantener sesión de Slack activa",
                    "sleep",
                    "infinity",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("No se pudo iniciar systemd-inhibit: {e}"))?;

            self.child = Some(child);
            self.active = true;
            self.prevent_display = prevent_display;
            Ok(())
        }

        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            self.active = true;
            self.prevent_display = prevent_display;
            Ok(())
        }
    }

    pub fn disable(&mut self) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.active = false;
        self.prevent_display = false;
    }
}

impl Drop for PowerGuard {
    fn drop(&mut self) {
        self.disable();
    }
}

/// Checks whether the macOS session screen is currently locked.
pub fn is_screen_locked() -> bool {
    #[cfg(target_os = "macos")]
    {
        let output = Command::new("/usr/sbin/ioreg")
            .args(["-n", "Root", "-d1"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();

        if let Ok(out) = output {
            if let Ok(stdout) = String::from_utf8(out.stdout) {
                return stdout.contains("\"CGSSessionScreenIsLocked\"=Yes")
                    || stdout.contains("CGSSessionScreenIsLocked\" = Yes");
            }
        }
        false
    }

    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}
