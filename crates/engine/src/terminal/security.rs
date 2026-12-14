//! What programs may only do with the user's consent: the switches the embedder sets (config
//! `[security]`), each off by default where the harm is real.

/// Escape sequences that can hurt the user, and whether programs may use them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SecurityPolicy {
    /// XTWINOPS 20 and 21 report the real icon label and title. A known injection vector: a
    /// title a program, or a file shown with `cat`, set is typed back into the shell's input.
    /// Off, the reports are empty, as xterm's are by default.
    pub allow_title_report: bool,
    /// DECUDK may define what the shifted function keys send. Off, definitions are ignored.
    pub allow_udk: bool,
    /// OSC 50 may change the font ([`super::Event::FontChange`]).
    pub allow_font_change: bool,
    /// OSC 46 and DEC mode 46 may log the program's output to a file it names
    /// ([`super::Event::LogFile`], [`super::Event::Logging`]): writing to any path the user can.
    pub allow_log_file: bool,
}

checkpoint!(SecurityPolicy {
    allow_title_report,
    allow_udk,
    allow_font_change,
    allow_log_file
});

impl Default for SecurityPolicy {
    fn default() -> Self {
        SecurityPolicy {
            allow_title_report: false,
            allow_udk: false,
            allow_font_change: true,
            allow_log_file: false,
        }
    }
}

impl super::Terminal {
    pub fn security_policy(&self) -> SecurityPolicy {
        self.security
    }

    /// Changes the policy (a config change); it applies to sequences from now on.
    pub fn set_security_policy(&mut self, policy: SecurityPolicy) {
        if !policy.allow_udk {
            self.cancel_udk_load();
        }
        if !policy.allow_log_file {
            self.set_logging(false);
        }
        self.security = policy;
    }
}
