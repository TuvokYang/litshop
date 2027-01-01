//! Semantic action resources, not string truncation or transliteration.
use gpui::SharedString;
use serde_json::Value;
use std::{env,ffi::OsString,fs,io::Write,path::{Path,PathBuf},sync::OnceLock};

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Locale{ZhCn,EnUs}
impl Locale{
    pub fn parse(s:&str)->Option<Self>{match s{"zh-CN"=>Some(Self::ZhCn),"en-US"=>Some(Self::EnUs),_=>None}}
    pub fn tag(self)->&'static str{match self{Self::ZhCn=>"zh-CN",Self::EnUs=>"en-US"}}
    /// gpui-component ships its English strings under "en", not "en-US".
    pub fn component_tag(self)->&'static str{match self{Self::ZhCn=>"zh-CN",Self::EnUs=>"en"}}
}
static LOCALE:OnceLock<Locale>=OnceLock::new();
static ZH:OnceLock<Value>=OnceLock::new();
static EN:OnceLock<Value>=OnceLock::new();
fn resources(locale:Locale)->&'static Value{
    match locale{
        Locale::ZhCn=>ZH.get_or_init(||serde_json::from_str(include_str!("../i18n/zh-CN.json")).expect("validated zh-CN resource")),
        Locale::EnUs=>EN.get_or_init(||serde_json::from_str(include_str!("../i18n/en-US.json")).expect("validated en-US resource")),
    }
}
pub fn locale()->Locale{*LOCALE.get().unwrap_or(&Locale::ZhCn)}
fn lookup(key:&str,field:&str,lang:Locale)->Option<&'static str>{resources(lang).get(key)?.get(field)?.as_str()}
fn missing(lang:Locale,full:bool)->&'static str{match(lang,full){
    (Locale::ZhCn,false)=>"未知",(Locale::EnUs,false)=>"Unknown",
    (Locale::ZhCn,true)=>"缺少界面资源",(Locale::EnUs,true)=>"Missing UI resource"
}}
fn value(key:&str,field:&str)->&'static str{
    lookup(key,field,locale()).unwrap_or_else(||{eprintln!("Missing UI resource: {key}.{field}");missing(locale(),field=="full")})
}
pub fn text(key:&str)->&'static str{value(key,"full")}
pub fn compact(key:&str)->&'static str{value(key,"compact")}

/// Render a localized template with named, already-formatted values.
/// Values are opaque: braces, user data and diagnostics are never reparsed,
/// truncated or translated. Only trusted embedded resources are templates.
fn render_template(template:&str, args:&[(&str,String)])->Option<String>{
    let mut remaining=template;
    let mut output=String::new();
    let mut used=std::collections::BTreeSet::new();
    if args.iter().map(|(name,_)|*name).collect::<std::collections::BTreeSet<_>>().len()!=args.len(){return None;}
    while let Some(start)=remaining.find('{'){
        let prefix=&remaining[..start];
        if prefix.contains('}'){return None;}
        output.push_str(prefix);
        let tail=&remaining[start+1..];
        let end=tail.find('}')?;
        let name=&tail[..end];
        if name.is_empty()||!name.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'){return None;}
        let (_,value)=args.iter().find(|(candidate,_)|*candidate==name)?;
        if !used.insert(name){return None;}
        output.push_str(value);
        remaining=&tail[end+1..];
    }
    if remaining.contains('}')||used.len()!=args.len(){return None;}
    output.push_str(remaining);
    Some(output)
}
pub fn format_text(key:&str,args:&[(&str,String)])->String{
    if let Some(result)=lookup(key,"full",locale()).and_then(|template|render_template(template,args)){return result;}
    // Missing/broken trusted resource must not hide a critical review value.
    // Log only the stable resource key, never the interpolated diagnostic.
    eprintln!("Invalid UI template: {key}");
    let mut fallback=missing(locale(),true).to_owned();
    for (name,value) in args{
        fallback.push_str(" · ");
        fallback.push_str(name);
        fallback.push_str(": ");
        fallback.push_str(value);
    }
    fallback
}

#[derive(Clone)]
pub struct ActionText{pub label:SharedString,pub full:SharedString,pub selected:bool}
pub fn action(key:&str)->ActionText{ActionText{label:compact(key).into(),full:text(key).into(),selected:resources(locale()).get(key).and_then(|v|v.get("selected")).and_then(Value::as_bool).unwrap_or(false)}}
/// Explicit user/content rows, not application command labels. These may be
/// longer than a command and must not be translated or truncated to two chars.
pub fn data(text:impl Into<SharedString>)->ActionText{let t=text.into();ActionText{label:t.clone(),full:t,selected:false}}
pub fn detail(key:&str,detail:impl std::fmt::Display)->ActionText{
    let mut a=action(key);a.full=format!("{} · {detail}",a.full).into();a
}
pub fn selected(mut a:ActionText,selected:bool)->ActionText{a.selected=selected;a}
pub fn choice_label(label:&str)->ActionText{
    action(match label{
        "本地"=>"choice-local",
        "远端"=>"choice-remote",
        "采用本地定义"=>"choice-local-local",
        "采用远端定义"=>"choice-remote-remote",
        "两者"=>"choice-both",
        "保留两者"=>"choice-both-both",
        "保留"=>"choice-keep",
        "全文"=>"choice-fulltext",
        "标题"=>"choice-title",
        "批注"=>"choice-annotation",
        "笔记"=>"choice-notes",
        "PDF 页"=>"choice-pdf",
        "PDF 页面"=>"choice-pdf-pdf",
        "网页"=>"choice-web",
        "电子书"=>"choice-epub",
        "语义来源"=>"choice-sources",
        "元数据"=>"choice-metadata",
        "字幕"=>"choice-captions",
        "纯文本"=>"choice-text",
        "原始附件"=>"choice-files",
        "采用共同基准"=>"choice-adopt-base",
        "采用本地"=>"choice-adopt-local",
        "采用远端"=>"choice-adopt-remote",
        "附件"=>"choice-attachment",
        "PDF 正文"=>"choice-pdf-text",
        "EPUB 章节正文"=>"choice-epub-text",
        "HTML 语义正文"=>"choice-html-text",
        "纯文本片段"=>"choice-plain-text",
        "字幕时间段"=>"choice-caption-text",
        _=>{eprintln!("Unmapped fixed choice: {label}");"missing-choice"}
    })
}
/// Localize known field *labels*, never an item's stored values.
pub fn metadata_label(label:&str)->&'static str{
    text(match label{
        "标题"=>"field.title",
        "作者"=>"field.creators",
        "日期"=>"field.date",
        "DOI"=>"field.doi",
        "出版物"=>"field.publication",
        "类型"=>"field.item_type",
        "网址"=>"field.url",
        "标签"=>"field.tags",
        "旧分类"=>"field.collections",
        "摘要"=>"field.abstract",
        "卷"=>"field.volume",
        "期"=>"field.issue",
        "页码"=>"field.page",
        "版次"=>"field.edition",
        "出版社"=>"field.publisher",
        "出版地"=>"field.publisher_place",
        "ISBN"=>"field.isbn",
        "ISSN"=>"field.issn",
        "语言"=>"field.language",
        "PMID"=>"field.pmid",
        "arXiv"=>"field.arxiv",
        "简称"=>"field.short_title",
        "期刊缩写"=>"field.journal_abbreviation",
        "引用键"=>"field.citation_key",
        "年份"=>"field.year",
        "来源"=>"field.source",
        "附件"=>"field.attachments",
        "文献 UUID"=>"field.uuid",
        "题名"=>"field.title",
        "旧分类路径"=>"field.collections",
        "短标题"=>"field.short_title",
        "引文键"=>"field.citation_key",
        "期刊简称"=>"field.journal_abbreviation",
        "条目类型"=>"field.item_type",
        "版本"=>"field.edition",
        _=>"missing-choice"
    })
}
pub fn item_type_label(kind:&str)->Option<&'static str>{
    Some(text(match kind{
      "article-journal"|"journalArticle"=>"item-type.journal-article",
      "article"|"article-magazine"|"magazineArticle"=>"item-type.article",
      "paper-conference"|"conferencePaper"=>"item-type.conference-paper",
      "book"=>"item-type.book","chapter"|"bookSection"=>"item-type.chapter",
      "thesis"=>"item-type.thesis","report"=>"item-type.report",
      litshop_core::RESEARCH_RESULT_ITEM_TYPE=>"result.title",
      "webpage"|"webPage"=>"item-type.webpage","dataset"=>"item-type.dataset",
      "patent"=>"item-type.patent","manuscript"=>"item-type.manuscript",
      "video"|"motion_picture"|"film"=>"item-type.video",
      "audio"|"song"=>"item-type.audio","document"=>"item-type.document",
      ""=>"item-type.literature",_=>return None
    }))
}
fn config_path()->Option<PathBuf>{
    #[cfg(target_os="windows")]
    {env::var_os("LOCALAPPDATA").map(PathBuf::from).map(|p|p.join("litshop").join("gui-locale"))}
    #[cfg(not(target_os="windows"))]
    {env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
        .or_else(||env::var_os("HOME").map(PathBuf::from).map(|p|p.join(".config")))
        .map(|p|p.join("litshop").join("gui-locale"))}
}
fn read_preference(path:&Path)->Option<Locale>{
    let meta=fs::metadata(path).ok()?;
    if !meta.is_file()||meta.len()>32{return None;}
    Locale::parse(fs::read_to_string(path).ok()?.trim())
}
pub fn preferred_locale()->Locale{config_path().as_deref().and_then(read_preference).unwrap_or_else(locale)}
fn write_preference(path:&Path,lang:Locale)->anyhow::Result<()>{
    let parent=path.parent().ok_or_else(||anyhow::anyhow!("Missing app config directory"))?;
    fs::create_dir_all(parent)?;
    let mut temporary=tempfile::NamedTempFile::new_in(parent)?;
    writeln!(temporary,"{}",lang.tag())?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|err|err.error)?;
    Ok(())
}
pub fn save_preference(lang:Locale,library_root:&Path)->anyhow::Result<()>{
    let path=config_path().ok_or_else(||anyhow::anyhow!("No app-local configuration directory"))?;
    anyhow::ensure!(path.is_absolute(),"App configuration directory must be absolute");
    let library=fs::canonicalize(library_root)?;
    let parent=path.parent().ok_or_else(||anyhow::anyhow!("Missing app config directory"))?;
    anyhow::ensure!(!parent.starts_with(&library),"Locale preference cannot be stored in the literature library");
    fs::create_dir_all(parent)?;
    anyhow::ensure!(!fs::canonicalize(parent)?.starts_with(&library),"Locale preference cannot be stored in the literature library");
    write_preference(&path,lang)
}
/// Explicit command line wins; persisted app-local preference precedes
/// environment default. Unsupported values fall back to zh-CN.
fn parse_startup(args:impl IntoIterator<Item=OsString>)->(Option<PathBuf>,Option<String>){
    let mut it=args.into_iter();let mut path=None;let mut explicit=None;
    while let Some(arg)=it.next(){
        if arg=="--locale"{explicit=Some(it.next().and_then(|v|v.into_string().ok()).unwrap_or_default());}
        else if let Some(value)=arg.to_str().and_then(|s|s.strip_prefix("--locale=")){explicit=Some(value.to_owned());}
        else if path.is_none(){path=Some(PathBuf::from(arg));}
    }
    (path,explicit)
}
fn choose_locale(explicit:Option<&str>,saved:Option<Locale>,environment:Option<&str>)->Locale{
    match explicit{Some(s)=>Locale::parse(s).unwrap_or(Locale::ZhCn),
        None=>saved.or_else(||environment.and_then(Locale::parse)).unwrap_or(Locale::ZhCn)}
}
pub fn startup(args:impl IntoIterator<Item=OsString>)->Option<PathBuf>{
    let (path,explicit)=parse_startup(args);
    let saved=config_path().as_deref().and_then(read_preference);
    let environment=env::var("LIT_LOCALE").ok();
    let _=LOCALE.set(choose_locale(explicit.as_deref(),saved,environment.as_deref()));path
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn actual_model_capacity_labels_keep_compact_contract_and_full_provenance(){
        for key in [
            "agent.settings.acp-context-choice","agent.settings.acp-output-choice",
            "agent.settings.acp-choice-unavailable","agent.settings.acp-capacity-note",
            "agent.live.cache-reuse-warning","agent.live.cache-reuse-warning-label",
            "agent.live.context-window-choice","agent.live.max-output-choice",
            "agent.live.context-tier","agent.live.output-tier","agent.live.input-capabilities","agent.disconnect",
        ]{
            for locale in [Locale::ZhCn,Locale::EnUs]{
                let compact=lookup(key,"compact",locale).expect("localized compact label");
                let full=lookup(key,"full",locale).expect("localized full label");
                assert!(match locale{Locale::ZhCn=>compact.chars().count()==2,Locale::EnUs=>compact.split_whitespace().count()==1},"{key}");
                assert!(!full.trim().is_empty(),"{key}");
                if key.starts_with("agent.settings.acp-"){assert!(full.contains("ACP"),"{key}");}
            }
        }
        assert_eq!(lookup("agent.live.cache-reuse-warning-label","full",Locale::ZhCn),Some("缓存可能不复用"));
        assert_eq!(lookup("agent.live.context-window-choice","full",Locale::ZhCn),Some("上下文窗口"));
        assert_eq!(lookup("agent.live.max-output-choice","full",Locale::ZhCn),Some("最大输出"));
        assert_eq!(lookup("agent.disconnect","full",Locale::ZhCn),Some("断开连接"));
    }
    #[test]
    fn resources_exact_key_parity_and_compact_labels(){
        let zh=resources(Locale::ZhCn).as_object().unwrap();let en=resources(Locale::EnUs).as_object().unwrap();
        assert_eq!(zh.keys().collect::<Vec<_>>(),en.keys().collect::<Vec<_>>());
        for (key,v) in zh{
            // Resource variants also include titles, prose, placeholders, status,
            // provider names and tooltips. Those consumers must retain complete
            // meaning rather than obey an unrelated button-width constraint.
            for (locale,entry) in [("zh-CN",v),("en-US",&en[key])]{
                for field in ["compact","full"]{
                    assert!(entry[field].as_str().is_some_and(|s|!s.trim().is_empty()),"missing {locale} {field}: {key}");
                }
            }
        }
        assert_eq!(lookup("coordinator-run","compact",Locale::ZhCn),Some("同步"));
        assert_eq!(lookup("coordinator-run","compact",Locale::EnUs),Some("Sync"));
        assert_eq!(lookup("meta-confirm-review","compact",Locale::ZhCn),Some("提交"));
    }


    // The reviewed inventory contains visible compact action labels, direct
    // action/detail consumers, and known indirect action-key tables (e.g. role
    // tools, reader modes and history navigation). Non-action prose is not
    // assigned an artificial width. Qualified entries deliberately preserve
    // exact localized scope, safety/confirmation distinctions or icon tips.
    #[test]
    fn actual_action_labels_follow_reviewed_compact_contract(){
        use std::collections::BTreeSet;
        let contract:serde_json::Value=serde_json::from_str(include_str!("../i18n/action-label-contract.json")).unwrap();
        let mut classified=BTreeSet::new();
        for row in contract["short"].as_array().unwrap(){
            let key=row.as_str().unwrap();
            assert!(classified.insert(key),"duplicate compact action {key}");
            let zh=lookup(key,"compact",Locale::ZhCn).expect(key);
            let en=lookup(key,"compact",Locale::EnUs).expect(key);
            assert_eq!(zh.chars().count(),2,"{key}");
            assert_eq!(en.split_whitespace().count(),1,"{key}");
        }
        for (key,entry) in contract["qualified"].as_object().unwrap(){
            assert!(classified.insert(key.as_str()),"duplicate qualified action {key}");
            assert!(entry["reason"].as_str().is_some_and(|reason|!reason.trim().is_empty()),"{key}");
            for (locale,expected) in [(Locale::ZhCn,"zh"),(Locale::EnUs,"en")]{
                let label=entry[expected].as_str().expect(key);
                assert_eq!(lookup(key,"compact",locale),Some(label),"{key}");
            }
        }
        assert!(classified.len()>500,"reviewed action inventory unexpectedly empty");
        // Detect direct literal call sites in real GUI source, without a regex
        // or inferring all resource uses as actions. Dynamic expressions and
        // key tables are enumerated explicitly in the same inventory above.
        fn validate_sources(dir:&std::path::Path,classified:&BTreeSet<&str>){
            for entry in std::fs::read_dir(dir).unwrap(){
                let path=entry.unwrap().path();
                if path.is_dir(){validate_sources(&path,classified);continue;}
                if path.extension().and_then(|ext|ext.to_str())!=Some("rs")
                    || path.file_name().and_then(|name|name.to_str())==Some("i18n.rs"){continue;}
                let source=std::fs::read_to_string(&path).unwrap();
                for name in ["i18n::action","i18n::detail","i18n::compact"]{
                    for (index,_) in source.match_indices(name){
                        if name=="i18n::compact"{
                            let prefix=source[..index].trim_end();
                            let prefix=prefix.strip_suffix("crate::").unwrap_or(prefix).trim_end();
                            // Only direct component .label or PromptButton
                            // uses are constrained; scalar/price/status and
                            // data output may use compact without being buttons.
                            if !prefix.ends_with(".label(") && !prefix.ends_with("PromptButton::new("){
                                continue;
                            }
                        }
                        let Some(args)=source[index+name.len()..].trim_start().strip_prefix('(') else{continue;};
                        let Some(first)=args.trim_start().strip_prefix('"') else{continue;};
                        let Some((key,_))=first.split_once('"') else{continue;};
                        assert!(classified.contains(key),"unclassified action {key} in {}",path.display());
                    }
                }
            }
        }
        validate_sources(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),&classified);
    }

    #[test]
    fn research_result_uses_the_existing_localized_title(){
        assert_eq!(item_type_label(litshop_core::RESEARCH_RESULT_ITEM_TYPE),Some(text("result.title")));
        assert_eq!(lookup("result.title","full",Locale::ZhCn),Some("研究成果"));
        assert_eq!(lookup("result.title","full",Locale::EnUs),Some("Research results"));
        assert_eq!(item_type_label("unknown-type"),None);
    }

    #[test]
    fn rich_note_menu_disambiguates_save_and_share_actions(){
        for locale in [Locale::ZhCn,Locale::EnUs] {
            let compact=["rich-save-continue","rich-save-close","rich-cancel","rich-share","rich-preview-toggle"]
                .iter().map(|key|lookup(key,"compact",locale).unwrap()).collect::<std::collections::BTreeSet<_>>();
            assert_eq!(compact.len(),5);
            let full=["rich-copy","rich-lossless-copy","rich-export","rich-html"]
                .iter().map(|key|lookup(key,"full",locale).unwrap()).collect::<std::collections::BTreeSet<_>>();
            assert_eq!(full.len(),4);
        }
    }

    #[test]
    fn named_templates_preserve_opaque_values_and_exact_locale_parameters(){
        let args=[("id",r"{title} \ raw 用户".into()),("revision","42".into())];
        let en=lookup("dynamic.plugin.revision","full",Locale::EnUs).unwrap();
        let zh=lookup("dynamic.plugin.revision","full",Locale::ZhCn).unwrap();
        assert_eq!(render_template(en,&args).as_deref(),Some(r"{title} \ raw 用户 · Revision 42"));
        assert_eq!(render_template(zh,&args).as_deref(),Some(r"{title} \ raw 用户 · 修订 42"));
        assert_eq!(render_template("{revision}: {id}",&args).as_deref(),Some(r"42: {title} \ raw 用户"));
        for malformed in ["{id}","{unknown} {revision}","{id} {id} {revision}","{{id}} {revision}","{id} {revision","{id} {revision}}"]{
            assert!(render_template(malformed,&args).is_none(),"{malformed}");
        }
        assert!(render_template("{id}",&[("id","a".into()),("id","b".into())]).is_none());
        let zh=resources(Locale::ZhCn).as_object().unwrap();
        for (key,v) in zh.iter().filter(|(k,_)|k.starts_with("dynamic.")){
            let template=v["full"].as_str().unwrap();
            let mut args=Vec::new();
            for tail in template.split('{').skip(1){
                let name=tail.split_once('}').unwrap().0;
                args.push((name,format!("VALUE[{name}]")));
            }
            for lang in [Locale::ZhCn,Locale::EnUs]{
                let rendered=render_template(lookup(key,"full",lang).unwrap(),&args).expect(key);
                for (_,value) in &args{assert_eq!(rendered.matches(value.as_str()).count(),1,"{key} {lang:?}");}
            }
        }
    }
    #[test]
    fn explicit_saved_environment_precedence_and_component_locale(){
        let args=["--locale=en-US","owned-library"].into_iter().map(OsString::from);
        let (path,explicit)=parse_startup(args);
        assert_eq!(path,Some(PathBuf::from("owned-library")));
        assert_eq!(choose_locale(explicit.as_deref(),Some(Locale::ZhCn),Some("zh-CN")),Locale::EnUs);
        let (_,explicit)=parse_startup(["--locale","unsupported"].into_iter().map(OsString::from));
        assert_eq!(choose_locale(explicit.as_deref(),Some(Locale::EnUs),Some("en-US")),Locale::ZhCn);
        assert_eq!(choose_locale(None,Some(Locale::EnUs),Some("zh-CN")),Locale::EnUs);
        assert_eq!(choose_locale(None,None,Some("en-US")),Locale::EnUs);
        assert_eq!(choose_locale(None,None,None),Locale::ZhCn);
        assert_eq!(Locale::EnUs.component_tag(),"en");
        assert_eq!(Locale::ZhCn.component_tag(),"zh-CN");
    }

    #[test]
    fn preference_is_app_local_atomic_and_invalid_fallback(){
        let td=tempfile::tempdir().unwrap();let path=td.path().join("config/gui-locale");
        write_preference(&path,Locale::EnUs).unwrap();assert_eq!(read_preference(&path),Some(Locale::EnUs));
        write_preference(&path,Locale::ZhCn).unwrap();assert_eq!(read_preference(&path),Some(Locale::ZhCn));
        fs::write(&path,"unsupported").unwrap();assert!(read_preference(&path).is_none());
    }
}
