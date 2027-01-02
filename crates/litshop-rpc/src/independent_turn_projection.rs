//! Coherent transient conversation projection while the ACP worker and owner
//! archive reducer advance independently. No action authority is inferred.
pub(crate) struct TurnProjection<'a> {
    pub turn: Option<u64>,
    pub preview: &'a str,
    pub preview_truncated: bool,
}

pub(crate) fn project_turn(pending: Option<u64>, active: Option<u64>, text: &str,
    was_truncated: bool, safe: bool) -> TurnProjection<'_> {
    let turn = pending.filter(|t| Some(*t) == active);
    let visible = turn.is_some() && safe && !text.is_empty();
    TurnProjection { turn, preview: if visible { text } else { "" },
        preview_truncated: visible && was_truncated }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_active_turn_retains_guarded_preview() {
        let p=project_turn(Some(4),Some(4),"stream",true,true);
        assert_eq!((p.turn,p.preview,p.preview_truncated),(Some(4),"stream",true));
    }
    #[test]
    fn completed_worker_before_archive_reduction_never_orphans_preview() {
        for active in [None,Some(5)] {
            let p=project_turn(Some(4),active,"old stream",true,true);
            assert_eq!((p.turn,p.preview,p.preview_truncated),(None,"",false));
        }
    }
    #[test]
    fn blocked_or_empty_preview_has_no_truncation_without_visible_text() {
        for (text,safe) in [("sensitive",false),("",true)] {
            let p=project_turn(Some(4),Some(4),text,true,safe);
            assert_eq!((p.turn,p.preview,p.preview_truncated),(Some(4),"",false));
        }
    }
    #[test]
    fn no_owned_pending_turn_never_adopts_worker_preview() {
        let p=project_turn(None,Some(4),"foreign",false,true);
        assert_eq!((p.turn,p.preview,p.preview_truncated),(None,"",false));
    }
}
