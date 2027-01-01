//! Exact two-dimensional tariff selection. No provider guessing, implicit
//! time-zone conversion, or estimates based on missing usage. A caller may
//! supply the provider's verified local time; the machine clock is never used.
use crate::{Price,PriceMeter};

/// Weekday is Monday=0 through Sunday=6; minute is 0..1439 in the
/// provider's billing timezone. A missing time intentionally gives no match
/// if there are any time-limited candidates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderLocalTime {
    pub weekday:u8,
    pub minute:u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TariffMatch<'a> {
    Known(&'a Price),
    Unknown,
    Ambiguous,
}

fn context_matches(price:&Price,tokens:u64)->bool {
    price.context_min_tokens.is_none_or(|v|tokens>=v) &&
        price.context_max_tokens_exclusive.is_none_or(|v|tokens<v)
}

fn is_time_limited(price:&Price)->bool {
    price.weekday_mask.is_some_and(|mask|mask!=0x7f)||price.time_start_minute.is_some()||price.time_end_minute.is_some()
}

fn time_matches(price:&Price,time:ProviderLocalTime)->bool {
    if time.weekday>=7||time.minute>=1440{return false}
    if price.weekday_mask.is_some_and(|mask|mask&(1u8<<time.weekday)==0){return false}
    match (price.time_start_minute,price.time_end_minute){
        (None,None)=>true,
        (Some(start),Some(end)) if start<1440&&end<=1440&&start<end=>time.minute>=start&&time.minute<end,
        (Some(start),Some(end)) if start<1440&&end<start=>time.minute>=start||time.minute<end,
        // Incomplete, zero-length, or invalid intervals are not tariffs.
        _=>false,
    }
}

/// Select one exact tariff row for a concrete provider/API id, meter,
/// context-length tier and (when necessary) provider-local time. Returns
/// Unknown rather than assuming a free tariff, and will not choose arbitrary
/// first/last matches in a corrupt or overlapping plan.
pub fn select_tariff<'a>(prices:&'a [Price],provider_id:&str,api_model_id:&str,meter:PriceMeter,context_tokens:u64,local_time:Option<ProviderLocalTime>)->TariffMatch<'a>{
    if local_time.is_some_and(|t|t.weekday>=7||t.minute>=1440){return TariffMatch::Unknown}
    let mut candidate=None;
    for price in prices.iter().filter(|p|p.provider_id==provider_id&&p.api_model_id==api_model_id&&p.meter==meter&&context_matches(p,context_tokens)) {
        if local_time.is_none()&&is_time_limited(price){return TariffMatch::Unknown}
        if local_time.is_some_and(|time|!time_matches(price,time)){continue}
        if candidate.is_some(){return TariffMatch::Ambiguous}
        candidate=Some(price);
    }
    candidate.filter(|price|price.rate_micros_per_million_tokens.is_some()).map_or(TariffMatch::Unknown,TariffMatch::Known)
}

/// Exact cost in millionths of a currency micro-unit. Only add meters with
/// an explicitly normalized provider billing count. Conversion to display
/// currency can be rounded once, after all components are summed.
pub fn exact_cost_numerator(rate_micros_per_million_tokens:u64,billed_tokens:u64)->u128 {
    u128::from(rate_micros_per_million_tokens)*u128::from(billed_tokens)
}

#[cfg(test)]
mod tests {
 use super::*;
 fn row(id:&str,lo:Option<u64>,hi:Option<u64>,hours:Option<(u16,u16)>,weekdays:Option<u8>,rate:Option<u64>)->Price{
  Price{id:id.into(),provider_id:"example".into(),api_model_id:"model".into(),meter:PriceMeter::Input,rate_micros_per_million_tokens:rate,context_min_tokens:lo,context_max_tokens_exclusive:hi,time_start_minute:hours.map(|x|x.0),time_end_minute:hours.map(|x|x.1),weekday_mask:weekdays,source_url:None}
 }
 fn time(weekday:u8,minute:u16)->Option<ProviderLocalTime>{Some(ProviderLocalTime{weekday,minute})}
 fn chosen<'a>(p:TariffMatch<'a>)->Option<&'a str>{match p{TariffMatch::Known(price)=>Some(price.id.as_str()),_=>None}}
 #[test]fn two_axes_with_exact_boundaries(){
  let p=[row("small-peak",None,Some(100_000),Some((480,1200)),None,Some(100)),row("small-night",None,Some(100_000),Some((1200,480)),None,Some(200)),row("large-peak",Some(100_000),None,Some((480,1200)),None,Some(300)),row("large-night",Some(100_000),None,Some((1200,480)),None,Some(400))];
  for (n,t,id) in [(99_999,479,"small-night"),(99_999,480,"small-peak"),(100_000,1199,"large-peak"),(100_000,1200,"large-night"),(100_000,0,"large-night")] {
   assert_eq!(chosen(select_tariff(&p,"example","model",PriceMeter::Input,n,time(0,t))),Some(id));
  }
  assert!(matches!(select_tariff(&p,"example","model",PriceMeter::Input,0,None),TariffMatch::Unknown));
  assert!(matches!(select_tariff(&p,"wrong","model",PriceMeter::Input,0,time(0,0)),TariffMatch::Unknown));
  assert!(matches!(select_tariff(&p,"example","model",PriceMeter::Output,0,time(0,0)),TariffMatch::Unknown));
 }
 #[test]fn unknown_is_not_zero_and_conflicts_fail_closed(){
  let p=[row("free",None,None,None,Some(1),Some(0)),row("missing",None,None,None,Some(2),None)];
  assert_eq!(chosen(select_tariff(&p,"example","model",PriceMeter::Input,1,time(0,2))),Some("free"));
  assert!(matches!(select_tariff(&p,"example","model",PriceMeter::Input,1,time(1,2)),TariffMatch::Unknown));
  assert!(matches!(select_tariff(&p,"example","model",PriceMeter::Input,1,time(7,2)),TariffMatch::Unknown));
  let p=[row("a",None,None,None,None,Some(1)),row("b",None,None,None,None,Some(2))];
  assert!(matches!(select_tariff(&p,"example","model",PriceMeter::Input,22,None),TariffMatch::Ambiguous));
  assert_eq!(exact_cost_numerator(15_000_000,1_000_000),15_000_000_000_000);
  assert_eq!(exact_cost_numerator(u64::MAX,u64::MAX),u128::from(u64::MAX)*u128::from(u64::MAX));
 }
}
