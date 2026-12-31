//! Commands act on the clicked reader tab, never on an implicit active tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CloseScope {
    This,
    Others,
    All,
    Left,
    Right,
}

impl CloseScope {
    pub(super) const MENU: [(Self, &'static str); 5] = [
        (Self::This, "reader.tabs.close"),
        (Self::Others, "reader.tabs.close-others"),
        (Self::All, "reader.tabs.close-all"),
        (Self::Left, "reader.tabs.close-left"),
        (Self::Right, "reader.tabs.close-right"),
    ];

    pub(super) fn includes(self, clicked: usize, i: usize) -> bool {
        match self {
            Self::This => i == clicked,
            Self::Others => i != clicked,
            Self::All => true,
            Self::Left => i < clicked,
            Self::Right => i > clicked,
        }
    }

    pub(super) fn enabled(self, clicked: usize, n: usize) -> bool {
        clicked < n && (0..n).any(|i| self.includes(clicked, i))
    }
}

#[cfg(test)]
mod tests {
    use super::CloseScope::*;
    #[test]
    fn command_targets_are_anchored_to_clicked_position() {
        let tabs = ["pdf", "epub", "html", "media"];
        for (scope, expected) in [
            (This, vec!["html"]), (Others, vec!["pdf", "epub", "media"]),
            (All, tabs.to_vec()), (Left, vec!["pdf", "epub"]), (Right, vec!["media"]),
        ] {
            let targets = tabs.iter().enumerate().filter(|(i, _)|scope.includes(2,*i))
                .map(|(_, v)|*v).collect::<Vec<_>>();
            assert_eq!(targets,expected);
        }
    }
    #[test]
    fn menu_disables_only_empty_or_stale_actions() {
        assert!(!Left.enabled(0,3)); assert!(!Right.enabled(2,3));
        assert!(!Others.enabled(0,1)); assert!(All.enabled(0,1));
        assert!(This.enabled(2,3)); assert!(Right.enabled(0,3));
        for (s,_) in super::CloseScope::MENU { assert!(!s.enabled(1,1)); }
    }
}
