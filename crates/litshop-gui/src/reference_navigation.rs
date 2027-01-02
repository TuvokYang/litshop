//! Latest-wins navigation for mounted, exact unit/attachment identities.
use super::*;
use crate::desktop_ui::TreeChild;

enum Target{
    Reference{collection:Option<String>,leaf:litshop_core::ItemSummary},
    Child{collection:Option<String>,leaf:litshop_core::ItemSummary,child:TreeChild},
    Table{unit:String,revision:u64},
    TableAttachment{unit:String,revision:u64,child:TreeChild},
    Group{collection:Option<String>,window:gpui::AnyWindowHandle},
    All{window:gpui::AnyWindowHandle},
}
struct Pending{epoch:Arc<()>,target:Target}
#[derive(Default)]
pub(super) struct NavigationQueue{pending:Option<Pending>,serial:u64}
impl NavigationQueue{
    pub(super) fn clear(&mut self){self.pending=None;self.serial=self.serial.wrapping_add(1);}
    fn queue(&mut self,epoch:&Arc<()>,target:Target){self.serial=self.serial.wrapping_add(1);self.pending=Some(Pending{epoch:epoch.clone(),target});}
    fn take(&mut self,epoch:&Arc<()>)->Option<Target>{self.pending.take().filter(|p|Arc::ptr_eq(&p.epoch,epoch)).map(|p|p.target)}
}
impl Workbench{
    fn queue_navigation(&mut self,target:Target,cx:&mut Context<Self>)->Result<bool>{
        if let Some(job)=self.job.as_ref(){
            anyhow::ensure!(job.reader_open||job.background_index,"后台写任务正在执行，请等待完成");
            // Reclicking the exact currently opening document is idempotent,
            // even if a different request had briefly been queued meanwhile.
            let same=job.reader_target.as_ref().is_some_and(|(unit,attachment,delta)|{
                let same_unit=|id:&str,revision:u64|unit==id&&self.item.as_ref().is_some_and(|m|m.id==id&&m.revision==revision);
                match &target{
                    Target::Reference{leaf,..}=>same_unit(&leaf.id,leaf.revision),
                    Target::Table{unit,revision}=>same_unit(unit,*revision),
                    Target::Child{leaf,child,..}=>same_unit(&leaf.id,leaf.revision)&&attachment==&child.id&&delta.is_none(),
                    Target::TableAttachment{unit,revision,child}=>same_unit(unit,*revision)&&attachment==&child.id&&delta.is_none(),
                    _=>false,
                }
            });
            if same{self.reference_navigation.clear();cx.notify();return Ok(true);}
            self.reference_navigation.queue(&self.library_open_epoch,target);
            cx.notify();Ok(true)
        }else{self.reference_navigation.clear();Ok(false)}
    }
    pub(super) fn queue_reference_leaf(&mut self,_stamp:u64,collection:Option<String>,leaf:litshop_core::ItemSummary,cx:&mut Context<Self>)->Result<bool>{
        self.queue_navigation(Target::Reference{collection,leaf},cx)
    }
    pub(super) fn queue_reference_child(&mut self,_stamp:u64,collection:Option<String>,leaf:litshop_core::ItemSummary,child:TreeChild,cx:&mut Context<Self>)->Result<bool>{
        self.queue_navigation(Target::Child{collection,leaf,child},cx)
    }
    pub(super) fn queue_reference_group(&mut self,_stamp:u64,collection:Option<String>,window:gpui::AnyWindowHandle,cx:&mut Context<Self>)->Result<bool>{
        self.queue_navigation(Target::Group{collection,window},cx)
    }
    pub(super) fn queue_reference_all(&mut self,window:gpui::AnyWindowHandle,cx:&mut Context<Self>)->Result<bool>{
        self.queue_navigation(Target::All{window},cx)
    }
    fn defer_group_navigation(&mut self,window:gpui::AnyWindowHandle,group:Option<Option<String>>,cx:&mut Context<Self>){
        let serial=self.reference_navigation.serial;let epoch=self.library_open_epoch.clone();let weak=cx.weak_entity();
        cx.defer(move|app|{
            let _=window.update(app,|_,window,app|{let _=weak.update(app,|this,cx|{
                if this.reference_navigation.serial!=serial||!Arc::ptr_eq(&epoch,&this.library_open_epoch)||this.mode!=WorkbenchMode::Library{return;}
                let result=match group{Some(collection)=>this.execute_reference_group(collection,window,cx),None=>this.desktop_reset_search(window,cx)};
                if let Err(e)=result{this.report(Err(e),"");}cx.notify();
            });});
        });
    }
    pub(super) fn open_table_unit(&mut self,unit:String,revision:u64,cx:&mut Context<Self>)->Result<()>{
        if self.queue_navigation(Target::Table{unit:unit.clone(),revision},cx)?{return Ok(());}
        self.execute_table_unit(unit,revision,cx)
    }
    pub(super) fn open_table_attachment(&mut self,unit:String,revision:u64,child:TreeChild,cx:&mut Context<Self>)->Result<()>{
        if self.queue_navigation(Target::TableAttachment{unit:unit.clone(),revision,child:child.clone()},cx)?{return Ok(());}
        self.execute_table_attachment(unit,revision,child,cx)
    }
    fn execute_table_attachment(&mut self,unit:String,revision:u64,child:TreeChild,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.guard_switch(cx),"Finish current reader draft or job");
        let m=self.lib()?.load(&unit)?;
        anyhow::ensure!(!m.deleted&&m.revision==revision,"Literature revision changed");
        let a=m.attachments.iter().find(|a|a.id==child.id&&a.version==child.version&&a.sha256==child.sha).cloned().context("Literature attachment changed")?;
        self.open_compact_attachment(m,a,cx)
    }
    fn execute_table_unit(&mut self,unit:String,revision:u64,cx:&mut Context<Self>)->Result<()>{
        let m=self.lib()?.load(&unit)?;
        anyhow::ensure!(!m.deleted&&m.revision==revision,"Literature revision changed");
        self.open_literature_last_view(m,cx)
    }
    pub(super) fn take_queued_reference(&mut self,cx:&mut Context<Self>)->bool{
        let Some(target)=self.reference_navigation.take(&self.library_open_epoch)else{return false};
        if self.mode!=WorkbenchMode::Library||self.library.is_none(){return false;}
        self.tabs.abort();self.cancel_literature_default();
        let result=match target{
            Target::Reference{collection,leaf}=>self.execute_reference_leaf(collection,leaf,cx),
            Target::Child{collection,leaf,child}=>self.execute_reference_child(collection,leaf,child,cx),
            Target::Table{unit,revision}=>self.execute_table_unit(unit,revision,cx),
            Target::TableAttachment{unit,revision,child}=>self.execute_table_attachment(unit,revision,child,cx),
            Target::Group{collection,window}=>{self.defer_group_navigation(window,Some(collection),cx);Ok(())},
            Target::All{window}=>{self.defer_group_navigation(window,None,cx);Ok(())},
        };
        if let Err(e)=result{self.report(Err(e),"");}
        true
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn leaf(id:&str)->litshop_core::ItemSummary{litshop_core::ItemSummary{id:id.into(),title:id.into(),revision:2}}
    #[test]fn latest_reader_reference_wins_and_never_crosses_owner_epoch(){
        let mut q=NavigationQueue::default();let epoch=Arc::new(());let other=Arc::new(());
        q.queue(&epoch,Target::Reference{collection:Some("folder".into()),leaf:leaf("a")});
        q.queue(&epoch,Target::Table{unit:"b".into(),revision:2});
        assert!(matches!(q.take(&epoch),Some(Target::Table{unit,revision:2}) if unit=="b"));assert!(q.take(&epoch).is_none());
        q.queue(&epoch,Target::Reference{collection:None,leaf:leaf("a")});assert!(q.take(&other).is_none());assert!(q.take(&epoch).is_none());
        q.queue(&epoch,Target::Reference{collection:None,leaf:leaf("b")});q.clear();assert!(q.take(&epoch).is_none());
    }
}
