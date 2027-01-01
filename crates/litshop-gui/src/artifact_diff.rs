//! Pure, bounded, byte-exact artifact diff. Neither file path nor workspace
//! authority enters the comparison. Inert display text is derived only after
//! computing the edit script from raw bytes, including line terminators.
use std::collections::BTreeMap;
const MAX_ROWS:usize=4096;
const MAX_CELLS:usize=4*1024*1024; // at most 8 MiB transient u16 LCS table.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Kind{Equal,Remove,Add}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Mode{Lines,Hex}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Ending{Lf,Crlf,None}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct Row{
    pub kind:Kind,pub old:Option<usize>,pub new:Option<usize>,
    pub text:String,pub ending:Option<Ending>,
}
#[derive(Debug)]
pub(super) struct View{
    pub mode:Mode,pub rows:Vec<Row>,pub split:Vec<SplitRow>,pub additions:usize,pub removals:usize,
}
/// Display alignment only. Equal lines share an index; changed runs align
/// their removed/added lines independently in original order. Empty cells
/// are missing lines, not fabricated source or semantic replacement pairs.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) struct SplitRow{pub old:Option<usize>,pub new:Option<usize>}
fn split_rows(rows:&[Row])->Vec<SplitRow>{
    let mut out=Vec::with_capacity(rows.len());let mut i=0;
    while i<rows.len(){
        if rows[i].kind==Kind::Equal{out.push(SplitRow{old:Some(i),new:Some(i)});i+=1;continue}
        let start=i;while i<rows.len()&&rows[i].kind!=Kind::Equal{i+=1;}
        let old=(start..i).filter(|j|rows[*j].kind==Kind::Remove).collect::<Vec<_>>();
        let new=(start..i).filter(|j|rows[*j].kind==Kind::Add).collect::<Vec<_>>();
        for j in 0..old.len().max(new.len()){out.push(SplitRow{old:old.get(j).copied(),new:new.get(j).copied()});}
    }
    out
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Unavailable{Rows,Cost}
fn tokens(bytes:&[u8],mode:Mode)->Result<Vec<&[u8]>,Unavailable>{
    let rows=match mode{
        Mode::Lines=>bytes.split_inclusive(|b|*b==b'\n').take(MAX_ROWS+1).collect::<Vec<_>>(),
        Mode::Hex=>bytes.chunks(16).take(MAX_ROWS+1).collect::<Vec<_>>(),
    };
    if rows.len()>MAX_ROWS{return Err(Unavailable::Rows)}
    Ok(rows)
}
fn display(bytes:&[u8],mode:Mode)->(String,Option<Ending>){
    match mode{
        Mode::Lines=>{
            let (body,ending)=if let Some(v)=bytes.strip_suffix(b"\r\n"){(v,Ending::Crlf)}
                else if let Some(v)=bytes.strip_suffix(b"\n"){(v,Ending::Lf)}else{(bytes,Ending::None)};
            // Whole files were checked UTF-8; splitting only at ASCII LF
            // preserves valid code point boundaries.
            let body=std::str::from_utf8(body).expect("checked text artifact");
            (crate::approval_visible(body),Some(ending))
        }
        Mode::Hex=>(bytes.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join(" "),None),
    }
}
fn emit(rows:&mut Vec<Row>,kind:Kind,old:Option<usize>,new:Option<usize>,a:&[&[u8]],b:&[&[u8]],mode:Mode){
    let bytes=match kind{Kind::Equal|Kind::Remove=>a[old.expect("old index")],Kind::Add=>b[new.expect("new index")]};
    let (text,ending)=display(bytes,mode);
    rows.push(Row{kind,old,new,text,ending});
}
/// Deterministic minimum insertion/deletion script via LCS over interned raw
/// line identities. Common prefix/suffix need no quadratic table. Cap the
/// remaining product strictly; do not substitute a misleading coarse diff.
pub(super) fn compare(before:&[u8],after:&[u8])->Result<View,Unavailable>{
    let mode=if std::str::from_utf8(before).is_ok()&&std::str::from_utf8(after).is_ok(){Mode::Lines}else{Mode::Hex};
    let a=tokens(before,mode)?;let b=tokens(after,mode)?;
    let prefix=a.iter().zip(&b).take_while(|(x,y)|x==y).count();
    let suffix=a[prefix..].iter().rev().zip(b[prefix..].iter().rev()).take_while(|(x,y)|x==y).count();
    let n=a.len()-prefix-suffix;let m=b.len()-prefix-suffix;
    let mut rows=Vec::with_capacity(a.len()+b.len());
    for i in 0..prefix{emit(&mut rows,Kind::Equal,Some(i),Some(i),&a,&b,mode);}
    let mut additions=0;let mut removals=0;
    if n==0||m==0{
        for i in prefix..prefix+n{emit(&mut rows,Kind::Remove,Some(i),None,&a,&b,mode);removals+=1;}
        for j in prefix..prefix+m{emit(&mut rows,Kind::Add,None,Some(j),&a,&b,mode);additions+=1;}
    }else{
        let stride=m+1;
        let cells=(n+1).checked_mul(stride).filter(|n|*n<=MAX_CELLS).ok_or(Unavailable::Cost)?;
        // Exact interned slices (not hashes) make table comparisons O(1),
        // even for many repeated long code lines.
        let mut map=BTreeMap::<&[u8],u16>::new();
        fn intern<'a>(map:&mut BTreeMap<&'a [u8],u16>,slice:&'a [u8])->u16{
            let next=map.len() as u16;
            *map.entry(slice).or_insert(next)
        }
        // Lifetime of each raw line is tied to the input buffers.
        let aa=a[prefix..prefix+n].iter().map(|s|intern(&mut map,s)).collect::<Vec<_>>();
        let bb=b[prefix..prefix+m].iter().map(|s|intern(&mut map,s)).collect::<Vec<_>>();
        let mut dp=Vec::<u16>::new();dp.try_reserve_exact(cells).map_err(|_|Unavailable::Cost)?;dp.resize(cells,0);
        for i in (0..n).rev(){
            for j in (0..m).rev(){
                dp[i*stride+j]=if aa[i]==bb[j]{1+dp[(i+1)*stride+j+1]}else{dp[(i+1)*stride+j].max(dp[i*stride+j+1])};
            }
        }
        let(mut i,mut j)=(0,0);
        while i<n||j<m{
            if i<n&&j<m&&aa[i]==bb[j]{
                emit(&mut rows,Kind::Equal,Some(prefix+i),Some(prefix+j),&a,&b,mode);i+=1;j+=1;
            }else if i<n&&(j==m||dp[(i+1)*stride+j]>=dp[i*stride+j+1]){
                emit(&mut rows,Kind::Remove,Some(prefix+i),None,&a,&b,mode);i+=1;removals+=1;
            }else{
                emit(&mut rows,Kind::Add,None,Some(prefix+j),&a,&b,mode);j+=1;additions+=1;
            }
        }
    }
    for k in 0..suffix{emit(&mut rows,Kind::Equal,Some(a.len()-suffix+k),Some(b.len()-suffix+k),&a,&b,mode);}
    let split=split_rows(&rows);Ok(View{mode,rows,split,additions,removals})
}

#[cfg(test)]
mod tests{
    use super::*;
    fn check(a:&[u8],b:&[u8])->View{
        let v=compare(a,b).unwrap();let aa=tokens(a,v.mode).unwrap();let bb=tokens(b,v.mode).unwrap();
        let mut old=Vec::new();let mut new=Vec::new();let(mut i,mut j)=(0,0);
        for r in &v.rows{
            if let Some(k)=r.old{assert_eq!(k,i);i+=1;old.extend_from_slice(aa[k]);}
            if let Some(k)=r.new{assert_eq!(k,j);j+=1;new.extend_from_slice(bb[k]);}
            if r.kind==Kind::Equal{assert_eq!(aa[r.old.unwrap()],bb[r.new.unwrap()]);}
        }
        assert_eq!(old,a);assert_eq!(new,b);
        assert_eq!(v.additions,v.rows.iter().filter(|r|r.kind==Kind::Add).count());
        assert_eq!(v.removals,v.rows.iter().filter(|r|r.kind==Kind::Remove).count());
        assert_eq!(v.split.iter().filter_map(|r|r.old).collect::<Vec<_>>(),
            v.rows.iter().enumerate().filter_map(|(i,r)|r.old.map(|_|i)).collect::<Vec<_>>());
        assert_eq!(v.split.iter().filter_map(|r|r.new).collect::<Vec<_>>(),
            v.rows.iter().enumerate().filter_map(|(i,r)|r.new.map(|_|i)).collect::<Vec<_>>());
        v
    }
    #[test]fn disjoint_edits_keep_middle_lines_neutral(){
        let v=check(b"same\nalpha=1\nunchanged\nbeta=2\nend\n",b"same\nalpha=3\nunchanged\nbeta=4\nend\n");
        assert_eq!((v.additions,v.removals),(2,2));
        let middle=v.rows.iter().find(|r|r.text=="unchanged").unwrap();
        assert_eq!((middle.kind,middle.old,middle.new),(Kind::Equal,Some(2),Some(2)));
        assert!(v.rows.iter().filter(|r|r.kind==Kind::Equal).count()==3);
        let v=check(b"x\nx\ny\nx\n",b"x\ny\nx\nx\n");assert_eq!((v.additions,v.removals),(1,1));
    }
    #[test]fn split_aligns_disjoint_edits_and_never_invents_missing_lines(){
        let v=check(b"start\na\nb\nkeep\nend\n",b"start\nc\nkeep\nx\ny\nend\n");
        let old=v.split.iter().map(|r|r.old.map(|i|v.rows[i].text.as_str())).collect::<Vec<_>>();
        let new=v.split.iter().map(|r|r.new.map(|i|v.rows[i].text.as_str())).collect::<Vec<_>>();
        assert_eq!(old,vec![Some("start"),Some("a"),Some("b"),Some("keep"),None,None,Some("end")]);
        assert_eq!(new,vec![Some("start"),Some("c"),None,Some("keep"),Some("x"),Some("y"),Some("end")]);
        let create=check(b"",b"x\ny");assert!(create.split.iter().all(|r|r.old.is_none()&&r.new.is_some()));
        assert_eq!(create.additions,2);assert_eq!(create.removals,0);
    }
    #[test]fn raw_crlf_final_newline_empty_and_mixed_binary_are_exact(){
        let v=check(b"one\r\ntwo\n",b"one\ntwo");
        assert_eq!((v.additions,v.removals),(2,2));
        assert!(v.rows.iter().any(|r|r.kind==Kind::Remove&&r.ending==Some(Ending::Crlf)));
        assert!(v.rows.iter().any(|r|r.kind==Kind::Add&&r.ending==Some(Ending::None)));
        assert_eq!(check(b"",b"\n").additions,1);
        assert!(check(b"",b"").rows.is_empty());
        let v=check(&[0xaa],b"aa");assert_eq!(v.mode,Mode::Hex);
        assert_eq!((v.additions,v.removals),(1,1));
        assert_eq!(v.rows[0].text,"aa");assert_eq!(v.rows[1].text,"61 61");
        let _=check("中\n".as_bytes(),b"literal\\n");
    }
    #[test]fn bom_preserved_eol_only_edit_distinguishes_all_terminators(){
        let a="\u{feff}<!doctype html><html><body><h1>Replication</h1>\r\n<p>Exact bytes</p></body></html>";
        let b="\u{feff}<!doctype html><html><body><h1>Replication</h1>\n<p>Exact bytes</p></body></html>\n";
        let v=check(a.as_bytes(),b.as_bytes());
        assert_eq!((v.additions,v.removals),(2,2));
        assert_eq!(v.rows.iter().map(|r|r.ending).collect::<Vec<_>>(),vec![Some(Ending::Crlf),Some(Ending::None),Some(Ending::Lf),Some(Ending::Lf)]);
        assert_eq!(v.rows[0].text,v.rows[2].text);
        assert_eq!(v.rows[1].text,v.rows[3].text);
        assert!(v.rows[0].text.starts_with("\\u{FEFF}"));
    }
    #[test]fn bounded_cost_and_large_common_prefix(){
        let a="a\n".repeat(2500);let b="b\n".repeat(2500);
        assert!(matches!(compare(a.as_bytes(),b.as_bytes()),Err(Unavailable::Cost)));
        let same="line\n".repeat(4000);
        let v=check(format!("{same}old\n").as_bytes(),format!("{same}new\n").as_bytes());
        assert_eq!((v.additions,v.removals),(1,1));
        assert!(matches!(compare("a\n".repeat(4097).as_bytes(),b""),Err(Unavailable::Rows)));
    }
}
