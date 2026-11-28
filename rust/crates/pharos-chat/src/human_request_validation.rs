//! Shared deterministic HumanRequest shape checks; caller enforces authority and time.
use super::{Answer, Spec};
fn valid(s:&str,max:usize)->bool { !s.trim().is_empty() && s.len()<=max }
pub fn valid_spec(spec:&Spec)->bool {
    valid(&spec.question,8192)
        && matches!(spec.kind.as_str(),"approval"|"clarification"|"choice")
        && matches!(spec.eligible.as_str(),"members"|"reviewers")
        && spec.options.len()<=32
        && spec.options.iter().all(|o|valid(&o.id,128)&&valid(&o.label,1024))
        && spec.options.iter().enumerate().all(|(i,o)|!spec.options[..i].iter().any(|p|p.id==o.id))
        && (spec.kind=="clarification" || !spec.options.is_empty())
}
pub fn valid_answer(spec:&Spec,answer:&Answer)->bool {
    !answer.text.as_ref().is_some_and(|s|!valid(s,8192))
        && !answer.option_id.as_ref().is_some_and(|id|!spec.options.iter().any(|o|&o.id==id))
        && (answer.option_id.is_some()||answer.text.is_some())
        && (spec.kind=="clarification"||answer.option_id.is_some())
}
#[cfg(test)]
mod tests {
 use super::*;use crate::human_requests::OptionItem;
 #[test] fn choices_and_clarifications_enforce_existing_domain_boundaries(){
  let mut s=Spec{kind:"choice".into(),question:"Choose".into(),options:vec![OptionItem{id:"yes".into(),label:"Yes".into()}],eligible:"reviewers".into(),expires_at:None};
  assert!(valid_spec(&s));assert!(valid_answer(&s,&Answer{option_id:Some("yes".into()),text:None}));assert!(!valid_answer(&s,&Answer{option_id:Some("no".into()),text:None}));assert!(!valid_answer(&s,&Answer{option_id:None,text:Some("note".into())}));
  s.options.push(s.options[0].clone());assert!(!valid_spec(&s));s.options.clear();assert!(!valid_spec(&s));s.kind="clarification".into();assert!(valid_spec(&s));assert!(valid_answer(&s,&Answer{option_id:None,text:Some("note".into())}));assert!(!valid_answer(&s,&Answer{option_id:None,text:Some("  ".into())}));
 }
}
