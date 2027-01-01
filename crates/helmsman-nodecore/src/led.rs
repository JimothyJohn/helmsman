//! What the green status light on the node-p4-poe board shows.

/// What the light tells apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shows {
    /// No Ethernet link: two blinks a second.
    NoLink,
    /// On the network with no program running (stopped, faulted or none):
    /// one second on, one second off.
    Idle,
    /// A program runs: on.
    Running,
}

impl Shows {
    /// A missing link comes first: with every device on Ethernet, a running
    /// program reaches nothing without it.
    #[must_use]
    pub const fn of(link_up: bool, running: bool) -> Self {
        match (link_up, running) {
            (false, _) => Self::NoLink,
            (true, false) => Self::Idle,
            (true, true) => Self::Running,
        }
    }

    /// Whether the light is on at `ms` since boot.
    #[must_use]
    pub const fn lit(self, ms: u64) -> bool {
        match self {
            Self::NoLink => ms % 500 < 250,
            Self::Idle => ms % 2000 < 1000,
            Self::Running => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_link_shows_even_while_a_program_runs() {
        assert_eq!(Shows::of(false, true), Shows::NoLink);
        assert_eq!(Shows::of(false, false), Shows::NoLink);
        assert_eq!(Shows::of(true, false), Shows::Idle);
        assert_eq!(Shows::of(true, true), Shows::Running);
    }

    #[test]
    fn the_three_patterns_differ() {
        let changes = |s: Shows| (1..4000u64).filter(|&ms| s.lit(ms) != s.lit(ms - 1)).count();
        assert_eq!(changes(Shows::NoLink), 15);
        assert_eq!(changes(Shows::Idle), 3);
        assert_eq!(changes(Shows::Running), 0);
        assert!(Shows::Running.lit(0));
    }
}
