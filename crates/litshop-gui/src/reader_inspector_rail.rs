//! Pure routing for reader rail shortcuts. No window, IO or agent action.
use crate::desktop_ui::Inspector;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LowerTab { Summary, History, Notes }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RailTool { Metadata(Inspector), Activity }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RailAction { Collapse { upper:bool }, OpenUpper(Inspector), OpenLower(LowerTab) }

pub(super) fn selected(tool:RailTool, visible:bool, top:bool, bottom:bool,
    upper:Inspector, lower:LowerTab)->bool {
    visible && match tool {
        RailTool::Metadata(Inspector::Notes)=>bottom && lower==LowerTab::Notes,
        RailTool::Metadata(tab)=>top && upper==tab,
        RailTool::Activity=>bottom && lower!=LowerTab::Notes,
    }
}

pub(super) fn action(tool:RailTool,visible:bool,top:bool,bottom:bool,
    upper:Inspector,lower:LowerTab,retained_lower:LowerTab)->RailAction {
    if selected(tool,visible,top,bottom,upper,lower) {
        return RailAction::Collapse{upper:matches!(tool,RailTool::Metadata(tab) if tab!=Inspector::Notes)};
    }
    match tool {
        RailTool::Metadata(Inspector::Notes)=>RailAction::OpenLower(LowerTab::Notes),
        RailTool::Metadata(tab)=>RailAction::OpenUpper(tab),
        RailTool::Activity=>RailAction::OpenLower(if retained_lower==LowerTab::History{LowerTab::History}else{LowerTab::Summary}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_original_metadata_shortcuts_select_independent_panes(){
        for tab in [Inspector::Info,Inspector::Abstract,Inspector::Attachments,Inspector::Annotations,Inspector::Tags,Inspector::Related]{
            let tool=RailTool::Metadata(tab);
            assert!(action(tool,true,false,true,Inspector::Info,LowerTab::Notes,LowerTab::Notes)==RailAction::OpenUpper(tab));
            assert!(selected(tool,true,true,true,tab,LowerTab::History));
            assert!(action(tool,true,true,true,tab,LowerTab::History,LowerTab::History)==RailAction::Collapse{upper:true});
        }
        let notes=RailTool::Metadata(Inspector::Notes);
        assert!(action(notes,true,true,true,Inspector::Related,LowerTab::Summary,LowerTab::Summary)==RailAction::OpenLower(LowerTab::Notes));
        assert!(action(notes,true,true,true,Inspector::Related,LowerTab::Notes,LowerTab::Notes)==RailAction::Collapse{upper:false});
        assert!(!selected(RailTool::Activity,true,true,true,Inspector::Related,LowerTab::Notes));
    }
    #[test]
    fn activity_reopens_retained_history_or_summary_and_never_erases_upper_choice(){
        let activity=RailTool::Activity;
        assert!(action(activity,true,true,false,Inspector::Attachments,LowerTab::Summary,LowerTab::History)==RailAction::OpenLower(LowerTab::History));
        assert!(action(activity,true,true,true,Inspector::Attachments,LowerTab::Notes,LowerTab::Notes)==RailAction::OpenLower(LowerTab::Summary));
        assert!(action(activity,true,true,true,Inspector::Attachments,LowerTab::History,LowerTab::History)==RailAction::Collapse{upper:false});
        assert!(action(activity,false,true,true,Inspector::Attachments,LowerTab::History,LowerTab::History)==RailAction::OpenLower(LowerTab::History));
        assert!(action(RailTool::Metadata(Inspector::Attachments),false,true,true,Inspector::Attachments,LowerTab::Summary,LowerTab::Summary)==RailAction::OpenUpper(Inspector::Attachments));
    }
}
