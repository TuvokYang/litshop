//! One verified initial literature page, constructed on the writer worker.
//! Do not expose an empty count or a partially refreshed GUI to the user.
use super::*;
use litshop_core::{DesktopItemPage,DesktopSort,FacetKind,FacetValue,LibraryOrganization};
use std::sync::Arc;

pub(super) struct StartupProjection{
    root:PathBuf,
    epoch:Arc<()>,
    sort:DesktopSort,
    facets:Vec<FacetValue>,
    organization:LibraryOrganization,
    unclassified:u64,
    page:DesktopItemPage,
    total:u64,
    selection:Option<UnitManifest>,
}
impl StartupProjection{
    pub(super) fn build(lib:&Library,root:PathBuf,epoch:Arc<()>,sort:DesktopSort,selected:Option<&str>)->Result<Self>{
        // The one writer lease stays on this worker while the projection is
        // assembled. The ordinary typed APIs verify the exact index marker
        // and collection organization, not an unverified cached UI snapshot.
        anyhow::ensure!(root.canonicalize()?==lib.root(),"Startup library identity changed");
        let page=lib.desktop_page(sort,None,None,Workbench::INITIAL_PAGE)?;
        let total=lib.summary_count()?;
        let organization=lib.organization()?;
        let unclassified=lib.desktop_unclassified_count()?;
        let facets=lib.list_facets(FacetKind::Collection)?;
        anyhow::ensure!(organization.revision==lib.organization()?.revision,"Startup organization changed");
        anyhow::ensure!(unclassified<=total&&(page.items.len() as u64)<=total
            &&(total==0)==page.items.is_empty(),"Startup literature projection inconsistent");
        let wanted=selected.or_else(||page.items.first().map(|r|r.id.as_str()));
        let selection=wanted.map(|id|lib.load(id)).transpose()?;
        if let Some(m)=&selection{
            anyhow::ensure!(!m.deleted&&Some(m.id.as_str())==wanted,"Startup selected literature changed");
            if let Some(row)=page.items.iter().find(|row|row.id==m.id){
                anyhow::ensure!(m.revision==row.revision,"Startup selected literature revision changed");
            }
        }
        Ok(Self{root,epoch,sort,facets,organization,unclassified,page,total,selection})
    }
    fn matches(&self,root:&Path,epoch:&Arc<()>,sort:DesktopSort,filtered:bool)->bool{
        self.root==root&&Arc::ptr_eq(&self.epoch,epoch)&&self.sort==sort&&!filtered
    }
}
impl Workbench{
    pub(super) fn apply_startup_projection(&mut self,p:StartupProjection)->Result<()>{
        let filtered=self.stable_org.active_unclassified||self.stable_org.active_collection.is_some()||self.stable_org.active_saved.is_some()
            ||self.search_hits.is_some()||self.search_pending||!self.tag_facets.tags().is_empty()||self.trash.open;
        anyhow::ensure!(self.library.is_some()&&self.rows_library_total.is_none()
            &&p.matches(&self.root,&self.library_open_epoch,self.desktop.native_sort(),filtered),
            "Initial literature projection expired");
        // No filesystem calls or asynchronous task dispatch occur below.
        self.tag_facets.bind_root(&self.root);
        self.tag_facets.invalidate();
        self.install_initial_organization(p.organization,p.unclassified);
        self.facets_collections=p.facets;
        self.desktop.replace_page(&p.page.items);
        self.rows_next=p.page.next;
        self.rows=p.page.items.into_iter().map(|r|(r.id,r.title)).collect();
        self.selected=p.selection.as_ref().map(|m|m.id.clone());
        self.item=p.selection;
        self.rows_total=p.total;
        self.rows_library_total=Some(p.total);
        Ok(())
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn real_initial_projection_preserves_empty_and_nonempty_unclassified_and_explicit_selection()->Result<()>{
        let tmp=tempfile::tempdir()?;let root=tmp.path().join("library");
        let mut lib=Library::open(&root)?;
        let epoch=Arc::new(());let sort=DesktopSort::default();
        let empty=StartupProjection::build(&lib,root.clone(),epoch.clone(),sort,None)?;
        assert_eq!(empty.total,0);assert_eq!(empty.unclassified,0);assert!(empty.page.items.is_empty()&&empty.selection.is_none());
        let group=lib.create_collection(lib.organization()?.revision,"Filed",None)?;
        let a=lib.create("A")?;let b=lib.create("B")?;
        lib.set_collection_membership(&b,lib.load(&b)?.revision,&group,true)?;
        let p=StartupProjection::build(&lib,root.clone(),epoch.clone(),sort,None)?;
        assert_eq!(p.total,2);assert_eq!(p.unclassified,1);
        assert_eq!(p.page.items.iter().map(|r|r.id.as_str()).collect::<Vec<_>>(),vec![a.as_str(),b.as_str()]);
        assert_eq!(p.selection.as_ref().map(|m|m.id.as_str()),Some(a.as_str()));assert_eq!(p.organization.collections.len(),1);
        assert_eq!(p.facets.iter().find(|f|f.value==litshop_core::collection_membership_key(&group).unwrap()).map(|f|f.count),Some(1));
        let explicit=StartupProjection::build(&lib,root.clone(),epoch.clone(),sort,Some(&b))?;
        assert_eq!(explicit.selection.as_ref().map(|m|m.id.as_str()),Some(b.as_str()));
        assert!(explicit.matches(&root,&epoch,sort,false));assert!(!explicit.matches(&root,&epoch,sort,true));
        assert!(!explicit.matches(&root,&Arc::new(()),sort,false));
        assert!(!explicit.matches(&tmp.path().join("other"),&epoch,sort,false));
        let alternate=DesktopSort{direction:litshop_core::DesktopSortDirection::Descending,..sort};
        assert!(!explicit.matches(&root,&epoch,alternate,false));
        Ok(())
    }
}
