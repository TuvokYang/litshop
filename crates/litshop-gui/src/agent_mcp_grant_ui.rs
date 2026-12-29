//! Local draft MCP selection from owner-populated cached connection catalog.
//! No list, network or connection operation is issued by rendering this menu.
use super::*;
use litshop_plugins::mcp_client::CatalogKind;
use litshop_research::outbound_mcp::McpSelection;
impl AgentWindow {
    pub(super) fn render_mcp_selection(&self,c:&Conversation,cx:&mut Context<Self>)->impl IntoElement {
        let manager=self.outbound_mcp_manager.clone();
        let write=c.research_mode.write();
        let selected=c.mcp_selections.clone();
        let label:String=if selected.is_empty(){i18n::compact("research.mcp.scope").into()}else{format!("MCP ({})",selected.len())};
        let weak=cx.weak_entity();let id=c.id.clone();
        // Label carries the action and selected count; no redundant icon.
        Button::new("agent-mcp-grant").small().ghost().label(label).tooltip(i18n::text("research.mcp.scope"))
            .dropdown_menu(move|menu,_,_|{
                let mut menu=menu;
                let clear_weak=weak.clone();let clear_id=id.clone();
                menu=menu.item(PopupMenuItem::new(i18n::text("research.mcp.clear")).on_click(move|_,_,cx|{
                    let _=clear_weak.update(cx,|this,cx|{
                        if this.active==clear_id{if let Some(c)=this.conversations.get_mut(&clear_id){
                            if !c.connected&&!c.busy&&c.messages.is_empty()&&c.local_history.is_none(){c.mcp_selections.clear();if c.research_scope==ResearchScopeChoice::ExternalOnly&&c.browser_share.is_none(){c.research_scope=if c.public_search.is_some(){ResearchScopeChoice::PublicOnly}else{ResearchScopeChoice::Selected};}}
                        }}this.clear_review();cx.notify();
                    });
                }));
                let mut choices=Vec::new();
                // Build only when the menu opens. Shared Arc snapshots prevent
                // cloning the complete catalog per individual descriptor.
                'connections: for connection in manager.connections(){
                    for kind in [CatalogKind::Tools,CatalogKind::Resources]{
                        if kind==CatalogKind::Tools&&!write{continue;}
                        if let Ok(snapshot)=manager.catalog_snapshot(connection.id,kind){
                            let snapshot=Arc::new(snapshot);
                            let key=if kind==CatalogKind::Tools{"name"}else{"uri"};
                            for entry in &snapshot.entries{
                                if choices.len()>=128{break 'connections;}
                                if let Some(identity)=entry[key].as_str(){
                                    if let Ok(choice)=McpSelection::from_snapshot(snapshot.clone(),identity){
                                        let label=format!("{} · {}",approval_visible(&connection.server_id),approval_visible(identity));
                                        choices.push((label,choice));
                                    }
                                }
                            }
                        }
                    }
                }
                for (label,choice) in &choices{
                    let selected_now=selected.iter().any(|s|s.same_target(choice));
                    let label=format!("{}{}",if selected_now{"✓ "}else{""},label);
                    let choice=choice.clone();let weak=weak.clone();let id=id.clone();
                    menu=menu.item(PopupMenuItem::new(label).on_click(move|_,_,cx|{
                        let _=weak.update(cx,|this,cx|{
                            if this.active==id{if let Some(c)=this.conversations.get_mut(&id){
                                if !c.connected&&!c.busy&&c.messages.is_empty()&&c.local_history.is_none(){
                                    if let Some(index)=c.mcp_selections.iter().position(|s|s.same_target(&choice)){c.mcp_selections.remove(index);}
                                    else if c.mcp_selections.len()<8{c.mcp_selections.push(choice.clone());}
                                    if !c.mcp_selections.is_empty()&&c.project_binding.is_none(){c.research_scope=ResearchScopeChoice::ExternalOnly;}
                                    else if c.mcp_selections.is_empty()&&c.research_scope==ResearchScopeChoice::ExternalOnly&&c.browser_share.is_none(){c.research_scope=if c.public_search.is_some(){ResearchScopeChoice::PublicOnly}else{ResearchScopeChoice::Selected};}
                                }
                            }}this.clear_review();cx.notify();
                        });
                    }));
                }
                menu
            })
    }
}
