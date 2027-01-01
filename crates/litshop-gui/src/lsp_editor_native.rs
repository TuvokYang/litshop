//! Actual GPUI styling for the host-normalized projection. This does NOT
//! inject text into native InputState or wire its unsafe Markdown popovers.
use crate::lsp_editor_projection::{CurrentProjection,Severity,Stamp};
use gpui::{App,Div,ElementId,HighlightStyle,InteractiveText,ParentElement,Styled,StyledText,UnderlineStyle,Window,div,px};
use gpui_component::{ActiveTheme,highlighter::LanguageRegistry};
use std::{path::Path,ops::Range,collections::BTreeMap};

/// Never use LanguageRegistry::language as the check: its fallback is JSON
/// when optional language grammars aren't compiled. Exact registry keys only.
fn grammar_candidate(path:&Path)->Option<&'static str>{
    let raw=path.extension()?.to_str()?;
    if raw=="C"{return Some("cpp")}
    let ext=raw.to_ascii_lowercase();
    Some(match ext.as_str(){
        "json"=>"json","py"|"pyw"|"pyi"=>"python","ts"|"mts"|"cts"=>"typescript","tsx"=>"tsx","js"|"jsx"|"mjs"|"cjs"=>"javascript",
        "c"=>"c","cpp"|"cc"|"cxx"|"hpp"|"hh"|"hxx"=>"cpp",
        "rs"=>"rust","md"|"markdown"=>"markdown","html"|"htm"|"xhtml"=>"html","css"=>"css",
        "go"=>"go","java"=>"java","toml"=>"toml","yaml"|"yml"=>"yaml","sh"|"bash"=>"bash",
        "rb"=>"ruby","swift"=>"swift","sql"=>"sql","cmake"=>"cmake",
        "f"|"for"|"f77"|"f90"|"f95"|"f03"|"f05"|"f08"|"f18"|"fpp"=>"fortran","v"|"vh"=>"verilog","sv"|"svh"=>"systemverilog","vhd"|"vhdl"=>"vhdl",
        _=>return None,
    })
}
pub(crate) fn available_grammar(path:&Path)->Option<&'static str>{
    let name=grammar_candidate(path)?;
    LanguageRegistry::singleton().languages().iter().any(|x|x.as_ref()==name).then_some(name)
}
/// Theme-owned categories only (no server colors or arbitrary CSS).
fn semantic_style(name:&str,cx:&App)->Option<HighlightStyle>{
    let kind=match name{"namespace"|"class"|"interface"|"struct"|"type"|"typeParameter"=>"type",
        "enum"=>"enum","enumMember"|"number"=>"number","method"|"function"=>"function",
        "keyword"|"modifier"=>"keyword","comment"=>"comment","string"=>"string","regexp"=>"string.regex",
        "operator"=>"operator","property"=>"property","parameter"|"variable"=>"variable",
        "decorator"=>"attribute","macro"=>"preproc",_=>return None};
    // Underline belongs to diagnostics; don't let a semantic theme style
    // replace it.
    cx.theme().highlight_theme.style.syntax.style(kind).map(|mut s|{s.underline=None;s})
}
fn wave(severity:Option<Severity>,cx:&App)->HighlightStyle{
    let status=&cx.theme().highlight_theme.style.status;
    let color=match severity{Some(Severity::Error)=>status.error(cx),Some(Severity::Warning)=>status.warning(cx),
        Some(Severity::Info)=>status.info(cx),Some(Severity::Hint)=>status.hint(cx),None=>cx.theme().muted_foreground};
    HighlightStyle{underline:Some(UnderlineStyle{color:Some(color),thickness:px(1.),wavy:true}),..Default::default()}
}
fn clip(a:Range<usize>,line:&Range<usize>)->Option<Range<usize>>{
    let from=a.start.max(line.start);let to=a.end.min(line.end);
    (from<to).then(||from-line.start..to-line.start)
}
/// Paint one visible line of an exact current projection. Token and
/// diagnostic changes combine; overlapping errors take deterministic
/// precedence. Zero-length diagnostics have no fictitious colored byte.
/// An owner can display their inert text at the exact caret using
/// current_hover below.
pub(crate) fn styled_line(view:&CurrentProjection<'_>,line:usize,cx:&App)->Option<StyledText>{
    let(text,bounds)=view.line(line)?;
    let mut token_styles=vec![];
    if let Some(tokens)=view.tokens(){
        // Valid tokens are globally sorted and non-overlapping.
        let begin=tokens.partition_point(|t|t.bytes.end<=bounds.start);
        for t in tokens[begin..].iter().take_while(|t|t.bytes.start<bounds.end){
            if let Some((range,style))=clip(t.bytes.start..t.bytes.end,&bounds).zip(semantic_style(&t.token_type,cx)){token_styles.push((range,style));}
        }
    }
    // Sweep diagnostic endpoints into nonoverlapping highest-severity
    // wave ranges. GPUI's combine_highlights can then blend token color
    // with the single deterministic wave at any byte.
    let mut endpoints:BTreeMap<usize,Vec<(bool,Option<Severity>)>>=BTreeMap::new();
    if let Some(items)=view.diagnostics(){
        for d in items{
            if let Some(r)=clip(d.bytes.start..d.bytes.end,&bounds){
                endpoints.entry(r.start).or_default().push((true,d.severity));
                endpoints.entry(r.end).or_default().push((false,d.severity));
            }
        }
    }
    let mut active:BTreeMap<Option<Severity>,usize>=BTreeMap::new();let mut previous=0;let mut waves=vec![];
    for (at,changes) in endpoints{
        if previous<at{
            if let Some((&severity,_))=active.last_key_value(){waves.push((previous..at,wave(severity,cx)));}
        }
        for (start,severity) in changes{
            if start{*active.entry(severity).or_default()+=1;}
            else if let Some(n)=active.get_mut(&severity){*n-=1;if *n==0{active.remove(&severity);}}
        }
        previous=at;
    }
    let styles=gpui::combine_highlights(token_styles,waves).collect::<Vec<_>>();
    Some(StyledText::new(text.to_owned()).with_highlights(styles))
}
/// Reacquire CurrentProjection on every owner hover/caret render. No stored
/// gpui-component DiagnosticPopover/HoverPopover or Markdown parser.
pub(crate) fn current_hover(view:&CurrentProjection<'_>,line:usize,byte_in_line:usize)->Option<String>{
    let(text,bounds)=view.line(line)?;
    if byte_in_line>text.len()||!text.is_char_boundary(byte_in_line){return None}
    view.hover_text_at(bounds.start+byte_in_line)
}
/// The actual GPUI text hit-test forwards a byte position together with
/// the exact rendered stamp/sequence. The owner must re-acquire/check
/// its current Projection before presenting hover_element. No built-in
/// tooltip caches an untrusted message here.
pub(crate) fn interactive_line(
    id:impl Into<ElementId>,view:&CurrentProjection<'_>,line:usize,cx:&App,
    hover:impl Fn(&Stamp,u64,usize,Option<usize>,&mut Window,&mut App)+'static,
)->Option<InteractiveText>{
    let styled=styled_line(view,line,cx)?;
    let stamp=view.stamp().clone();let sequence=view.sequence();
    Some(InteractiveText::new(id,styled).on_hover(move|offset,_,window,cx|hover(&stamp,sequence,line,offset,window,cx)))
}
/// Inert, bounded human-readable detail for an owner-controlled overlay.
pub(crate) fn hover_element(view:&CurrentProjection<'_>,line:usize,byte_in_line:usize)->Option<Div>{
    let text=current_hover(view,line,byte_in_line)?;
    let mut display=text.chars().take(4096).collect::<String>();
    if display.len()<text.len(){display.push('…');}
    Some(div().max_w(px(380.)).p_2().text_sm().whitespace_normal().child(display))
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn lsp_render_known_grammar_only_no_json_fallback(){
        assert_eq!(available_grammar(Path::new("document.json")),Some("json"));
        assert_eq!(available_grammar(Path::new("notes.txt")),None);
        assert_eq!(available_grammar(Path::new("unknown.extension")),None);
        if !LanguageRegistry::singleton().languages().iter().any(|x|x.as_ref()=="python"){
            assert_eq!(available_grammar(Path::new("script.py")),None);
        }
        assert_eq!(grammar_candidate(Path::new("module.F90")),Some("fortran"));
        assert_eq!(grammar_candidate(Path::new("design.sv")),Some("systemverilog"));
        assert_eq!(grammar_candidate(Path::new("design.v")),Some("verilog"));
    }
}
