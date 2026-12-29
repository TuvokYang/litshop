//! Per-user list of explicitly remembered library roots. A profile stores a
//! label and canonical path only; every window owns an independent Core lock,
//! reader state, secrets, sync identity, plugin registry and MCP authorization.
use super::*;
const MAX_PROFILES: usize = 256;
#[derive(Clone, Debug, Eq, PartialEq)]
struct Profile {
    label: String,
    root: PathBuf,
}
pub struct Profiles {
    pub show: bool,
    profiles: Vec<Profile>,
    error: Option<String>,
}
fn profile_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("litshop/profiles.json"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
            .map(|p| p.join("litshop/profiles.json"))
    }
}
impl Profiles {
    pub fn new() -> Self {
        let mut out = Self {
            show: false,
            profiles: vec![],
            error: None,
        };
        if let Err(e) = out.reload() {
            out.error = Some(crate::i18n::format_text("dynamic.settings.read-failed",&[("error",format!("{e:#}"))]));
        }
        out
    }
    fn reload(&mut self) -> Result<()> {
        let path = profile_path().context("没有可用的本机配置目录")?;
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.profiles.clear();
                self.error = None;
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        };
        anyhow::ensure!(
            !meta.file_type().is_symlink() && meta.is_file() && meta.len() <= 1024 * 1024,
            "配置文件非法"
        );
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
        anyhow::ensure!(json["version"].as_u64() == Some(1), "未知配置格式");
        let profiles = json["profiles"].as_array().context("缺少 profiles")?;
        anyhow::ensure!(profiles.len() <= MAX_PROFILES, "配置列表超限");
        let mut out = vec![];
        for v in profiles {
            let label = v["label"]
                .as_str()
                .filter(|x| !x.is_empty() && x.len() <= 1024)
                .context("无效名称")?
                .to_owned();
            let root: PathBuf = serde_json::from_value(v["root"].clone())?;
            anyhow::ensure!(root.is_absolute(), "文献库路径不是绝对路径");
            out.push(Profile { label, root });
        }
        self.profiles = out;
        self.error = None;
        Ok(())
    }
    fn save(&self) -> Result<()> {
        anyhow::ensure!(self.error.is_none(), "配置现有内容无效，拒绝覆盖");
        let path = profile_path().context("没有本机配置目录")?;
        let dir = path.parent().unwrap();
        std::fs::create_dir_all(dir)?;
        anyhow::ensure!(
            !std::fs::symlink_metadata(dir)?.file_type().is_symlink(),
            "配置路径不得为符号链接"
        );
        let rows = self
            .profiles
            .iter()
            .map(|p| serde_json::json!({"label":p.label,"root":p.root}))
            .collect::<Vec<_>>();
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(&serde_json::to_vec_pretty(
            &serde_json::json!({"version":1,"profiles":rows}),
        )?)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
}
pub fn open_library_window(root: PathBuf, startup: Option<PathBuf>, cx: &mut App) -> Result<()> {
    let label = root
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(1060.), px(650.))),
            titlebar: Some(TitlebarOptions {
                title: Some(format!("litshop · {label}").into()),
                appears_transparent: false,
                traffic_light_position: None,
            }),
            app_id: Some("org.litshop.desktop".into()),
            ..Default::default()
        },
        move |window, cx| {
            let view = cx.new(|cx| Workbench::new(root, startup, window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        },
    )?;
    Ok(())
}
impl Workbench {
    fn remember_current_profile(&mut self) -> Result<()> {
        let root = self.root.canonicalize()?;
        self.profiles.reload()?;
        anyhow::ensure!(
            self.profiles.profiles.len() < MAX_PROFILES
                || self.profiles.profiles.iter().any(|p| p.root == root),
            "配置数量超限"
        );
        if !self.profiles.profiles.iter().any(|p| p.root == root) {
            let label = root
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            self.profiles.profiles.push(Profile { label, root });
            if let Err(e) = self.profiles.save() {
                self.profiles.profiles.pop();
                return Err(e);
            }
        }
        Ok(())
    }
    fn forget_profile(&mut self, root: PathBuf) -> Result<()> {
        if MessageDialog::new()
            .set_title(crate::i18n::text("dialog.profiles-ui.remove-this-entry-from-the-local-library-list"))
            .set_description(crate::i18n::text("dialog.profiles-ui.only-the-path-entry-is-removed-library-files-literature-configura"))
            .set_buttons(MessageButtons::YesNo)
            .show()
            != MessageDialogResult::Yes
        {
            return Ok(());
        }
        self.profiles.reload()?;
        let old = self.profiles.profiles.clone();
        self.profiles.profiles.retain(|p| p.root != root);
        if let Err(e) = self.profiles.save() {
            self.profiles.profiles = old;
            return Err(e);
        }
        Ok(())
    }
    fn open_other_profile(&mut self, root: PathBuf, cx: &mut Context<Self>) -> Result<()> {
        let root = root.canonicalize()?;
        let current = self
            .root
            .canonicalize()
            .unwrap_or_else(|_| self.root.clone());
        anyhow::ensure!(current != root, "当前窗口已经是此库");
        anyhow::ensure!(
            !root.starts_with(&current) && !current.starts_with(&root),
            "不得将文献库嵌套在另一个库内"
        );
        // Prevent accidentally choosing this library's internal unit/staging
        // directories. Other profiles are not accessed unless explicitly opened.
        let mut parent = root.parent();
        while let Some(dir) = parent {
            if dir.join("units").is_dir()
                && dir.join("staging").is_dir()
                && dir.join("device").is_dir()
            {
                return Err(anyhow!("不能在现有文献库内部另建库"));
            }
            parent = dir.parent();
        }
        self.stop_browser_connector();
        open_library_window(root, None, cx)
    }
    pub fn profiles_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.profiles.show {
            return None;
        }
        Some(card().child(heading(crate::i18n::text("ui.profiles-ui.local-library-profiles-independent-windows")))
          .child(muted(crate::i18n::format_text("dynamic.library.current",&[("path",format!("{}",self.root.display()))])))
          .child(muted(crate::i18n::text("ui.profiles-ui.each-window-opens-an-independent-rust-core-library-and-sync-state-passwo")))
          .children(self.profiles.error.as_ref().map(|e|muted(e.clone())))
          .child(div().flex().flex_wrap().gap_2()
             .child(button("open-other-library",crate::i18n::action("open-other-library")).on_click(cx.listener(|this,_,window,cx|{let request=crate::file_picker::Request::folder().title(crate::i18n::text("dialog.profiles-ui.choose-an-independent-library-directory-an-empty-directory-can-cr"));if let Err(e)=this.pick_path(request,window,cx,|this,path,_,cx|this.open_other_profile(path,cx)){this.report(Err(e),"");}cx.notify();})))
             .child(button("remember-current-library",crate::i18n::action("remember-current-library")).on_click(cx.listener(|this,_,_,cx|{let res=this.remember_current_profile();this.report(res,crate::i18n::text("status.current-library-path-saved-locally"));cx.notify();})))
             .child(button("refresh-library-profiles",crate::i18n::action("refresh-library-profiles")).on_click(cx.listener(|this,_,_,cx|{let res=this.profiles.reload();this.report(res,crate::i18n::text("status.configuration-refreshed"));cx.notify();})))
             .child(button("hide-library-profiles",crate::i18n::action("hide-library-profiles")).on_click(cx.listener(|this,_,_,cx|{this.profiles.show=false;cx.notify();}))))
          .child(div().id("profile-list").max_h(px(160.)).overflow_y_scroll()
            .children(self.profiles.profiles.iter().enumerate().map(|(i,p)|{
                let open=p.root.clone();let remove=p.root.clone();
                div().flex().gap_2().items_center().child(muted(format!("{} · {}",p.label,p.root.display())))
                .child(button(("profile-open",i),crate::i18n::action("profile-open")).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.open_other_profile(open.clone(),cx){this.report(Err(e),"");}cx.notify();})))
                .child(button(("profile-forget",i),crate::i18n::action("profile-forget")).on_click(cx.listener(move|this,_,_,cx|{let res=this.forget_profile(remove.clone());this.report(res,crate::i18n::text("status.path-entry-removed-library-files-remain-intact"));cx.notify();})))
            }))))
    }
}
