//! Test-only streaming observation of the real Host; candidate, not compiled.
//! Requires dev-dependency http-body = "1". Never mounted in production.
use axum::{body::{Body, Bytes}, extract::{Request, State}, http::{Method, Uri}, middleware::Next, response::Response};
use http_body::{Body as HttpBody, Frame, SizeHint};
use serde_json::{json, Map, Value};
use std::{fs::{File, OpenOptions}, io::Write, os::unix::fs::OpenOptionsExt, path::Path, pin::Pin, sync::{Arc,Mutex}, task::{Context, Poll}};

const MAX_RECORDS: usize = 2000;
const MAX_TRACE_BYTES: usize = 2 * 1024 * 1024;
const MAX_RESPONSE: usize = 131072;
#[derive(Clone)]
pub(super) struct Trace(Arc<Mutex<Sink>>);
struct Sink { file:File, records:usize, bytes:usize, invalid:bool, marker:std::path::PathBuf }
impl Trace {
    pub(super) fn new(root:&Path)->Self {
        let file=OpenOptions::new().write(true).create_new(true).mode(0o600).open(root.join("http-trace.jsonl")).unwrap();
        Self(Arc::new(Mutex::new(Sink{file,records:0,bytes:0,invalid:false,marker:root.join("http-trace-invalid")})))
    }
    fn invalid(s:&mut Sink) {
        if !s.invalid { s.invalid=true; let _=OpenOptions::new().write(true).create_new(true).mode(0o600).open(&s.marker); }
    }
    fn write(&self, value:Value) {
        let mut s=self.0.lock().unwrap_or_else(|e|e.into_inner());
        if s.invalid {return;}
        let Ok(mut line)=serde_json::to_vec(&value) else {Self::invalid(&mut s);return}; line.push(b'\n');
        if s.records>=MAX_RECORDS || s.bytes.saturating_add(line.len())>MAX_TRACE_BYTES {Self::invalid(&mut s);return;}
        if s.file.write_all(&line).is_err() || s.file.flush().is_err() {Self::invalid(&mut s);return;}
        s.records+=1; s.bytes+=line.len();
    }
    fn mark_invalid(&self) { let mut s=self.0.lock().unwrap_or_else(|e|e.into_inner()); Self::invalid(&mut s); }
    pub(super) fn clean(&self)->bool { !self.0.lock().unwrap_or_else(|e|e.into_inner()).invalid }
}
#[derive(Default)]
struct Capture { bytes:Vec<u8>, complete:bool, failed:bool, oversize:bool }
impl Capture {
    fn add(&mut self, data:&Bytes, max:usize) {
        if self.failed || self.oversize {return;}
        if self.bytes.len().saturating_add(data.len())>max {self.bytes.clear();self.oversize=true;return;}
        self.bytes.extend_from_slice(data);
    }
    fn state(&self)->&'static str { if self.oversize {"oversize"} else if self.failed {"error"} else if self.complete {"complete"} else {"incomplete"} }
    fn json(&self)->Option<Value> { if self.complete && !self.oversize && !self.failed {serde_json::from_slice(&self.bytes).ok()} else {None} }
}
type SharedCapture=Arc<Mutex<Capture>>;
// Forwards all original frames (including trailers), errors, size hints and
// is_end_stream. Only a bounded copy of data is retained for extraction.
struct Tap { inner:Body, capture:SharedCapture, max:usize, on_drop:Option<Box<dyn FnOnce()+Send>> }
impl HttpBody for Tap {
    type Data=Bytes; type Error=axum::Error;
    fn poll_frame(mut self:Pin<&mut Self>,cx:&mut Context<'_>)->Poll<Option<Result<Frame<Bytes>,Self::Error>>> {
        let result=Pin::new(&mut self.inner).poll_frame(cx);
        match &result {
            Poll::Ready(Some(Ok(frame))) => if let Some(data)=frame.data_ref() { self.capture.lock().unwrap_or_else(|e|e.into_inner()).add(data,self.max); },
            Poll::Ready(Some(Err(_))) => self.capture.lock().unwrap_or_else(|e|e.into_inner()).failed=true,
            Poll::Ready(None) => self.capture.lock().unwrap_or_else(|e|e.into_inner()).complete=true,
            Poll::Pending => (),
        }
        result
    }
    fn is_end_stream(&self)->bool {self.inner.is_end_stream()}
    fn size_hint(&self)->SizeHint {self.inner.size_hint()}
}
impl Drop for Tap {
    fn drop(&mut self) {
        if self.inner.is_end_stream() {self.capture.lock().unwrap_or_else(|e|e.into_inner()).complete=true;}
        if let Some(f)=self.on_drop.take() {f();}
    }
}
#[derive(Clone)]
struct Route { path:String, kind:&'static str, tenant:String, channel:Option<String>, receipt:Option<String>, human_request:Option<String>, path_id:Option<String>, query_channel:Option<String>, limit:usize }
fn id(s:&str)->bool { !s.is_empty() && s.len()<=512 && s.bytes().all(|b|b.is_ascii_alphanumeric() || b==b'-' || b==b'_') }
fn route(method:&Method,uri:&Uri)->Option<Route> {
    let p:Vec<&str>=uri.path().split('/').filter(|x|!x.is_empty()).collect();
    if p.len()<7 || p[0..3]!=["api","v1","tenants"] || !id(p[3]) {return None;}
    let tenant=p[3].to_owned();
    let make=|kind,limit| Route{path:uri.path().to_owned(),kind,tenant:tenant.clone(),channel:None,receipt:None,human_request:None,path_id:None,query_channel:None,limit};
    if p[4..6]==["human-board","native"] {
        let mut r=match (method.as_str(),&p[6..]) {
            ("POST",["read"])=>make("read-request",32768),
            ("GET",["read",rid]) if id(rid)=>{let mut r=make("read-take",0);r.path_id=Some((*rid).into());r},
            ("POST",["answers"])=>make("answer",32768),
            ("GET",["answers",op]) if id(op)=>{let mut r=make("answer-status",0);r.path_id=Some((*op).into());r},
            _=>return None,
        };
        if r.kind=="answer-status" { let q=uri.query()?; let value=q.strip_prefix("channelId=")?; if !id(value) {return None;} r.query_channel=Some(value.into()); }
        return Some(r);
    }
    if p.len()>=10 && p[4]=="channels" && id(p[5]) && p[6]=="feedback" && id(p[7]) && p[8]=="security-reviews" && id(p[9]) {
        let mut r=match (method.as_str(),&p[10..]) {
            ("GET",[])=>make("security-get",0),
            ("POST",["view"])=>make("security-view",1024),
            ("POST",["decision"])=>make("security-decision",4096),
            _=>return None,
        };
        r.channel=Some(p[5].into());r.receipt=Some(p[7].into());r.human_request=Some(p[9].into());return Some(r);
    }
    None
}
fn select(v:Option<Value>,keys:&[&str])->Value {
    let mut out=Map::new();
    if let Some(Value::Object(obj))=v {for &key in keys {if let Some(v)=obj.get(key) {
        let safe=match v {
            Value::String(s) if key=="payloadHash" => s.len()==64 && s.bytes().all(|c|c.is_ascii_hexdigit()),
            Value::String(s) if key=="nodeId" => s.strip_prefix("ed25519:").is_some_and(|h|h.len()==64 && h.bytes().all(|c|c.is_ascii_hexdigit())),
            // Only these designated metadata fields, never nested objects or body text.
            Value::String(s) => !s.is_empty() && s.len()<=512 && !s.chars().any(char::is_control) && !s.starts_with("pha1_") && !s.starts_with("eyJ"),
            Value::Number(n) => n.is_i64() || n.is_u64(), _=>false
        };
        if safe {out.insert(key.into(),v.clone());}
    }}}
    Value::Object(out)
}
/// Applied as an outer layer to the exact Host router. Request/response bodies
/// remain streaming and are neither replaced with fabricated values nor consumed.
pub(super) async fn observe(State(trace):State<Trace>,req:Request,next:Next)->Response {
    let Some(route)=route(req.method(),req.uri()) else {return next.run(req).await};
    let method=req.method().to_string();
    let client=if req.headers().get("x-pharos-fixture-capture").and_then(|v|v.to_str().ok())==Some("1") {"capture"} else {"browser-or-other"};
    let (parts,body)=req.into_parts(); let req_cap=Arc::new(Mutex::new(Capture::default()));
    let wrapped=Body::new(Tap{inner:body,capture:req_cap.clone(),max:route.limit,on_drop:None});
    let response=next.run(Request::from_parts(parts,wrapped)).await;
    let (parts,body)=response.into_parts(); let status=parts.status.as_u16();
    let res_cap=Arc::new(Mutex::new(Capture::default())); let out_cap=res_cap.clone();
    let finish=move || {
        let req=req_cap.lock().unwrap_or_else(|e|e.into_inner()); let res=out_cap.lock().unwrap_or_else(|e|e.into_inner());
        let req_json=req.json(); let res_json=res.json();
        let req_parse=if route.limit==0 {"empty"} else if req_json.is_some() {"json"} else {"unavailable"};
        let res_parse=if res_json.is_some() {"json"} else {"unavailable"};
        if req.oversize || res.oversize || (status==200 && (res_parse!="json" || (route.limit>0 && req_parse!="json"))) {trace.mark_invalid(); return;}
        let selected_req=select(req_json,&["channelId","nodeId","sessionRef","grantId","grantRevision","kind","interactionId","revision","fingerprint","operationId","readRequestId","payloadHash","sourceRevision"]);
        let selected_res=select(res_json,&["requestId","operationId","state","payloadHash","sourceRevision"]);
        trace.write(json!({"method":method,"client":client,"path":route.path,"kind":route.kind,"tenantId":route.tenant,"channelId":route.channel,"receiptId":route.receipt,"humanRequestId":route.human_request,"pathId":route.path_id,"queryChannelId":route.query_channel,"status":status,"requestState":req.state(),"requestParse":req_parse,"responseState":res.state(),"responseParse":res_parse,"request":selected_req,"response":selected_res}));
    };
    Response::from_parts(parts,Body::new(Tap{inner:body,capture:res_cap,max:MAX_RESPONSE,on_drop:Some(Box::new(finish))}))
}

#[cfg(test)]
mod controls {
    use super::*;
    use std::{collections::VecDeque, future::poll_fn, io};
    use axum::{http::{HeaderMap, HeaderValue, StatusCode}, routing::post, Router};
    use tower::ServiceExt;

    struct Script(VecDeque<Result<Frame<Bytes>, io::Error>>);
    impl HttpBody for Script {
        type Data=Bytes; type Error=io::Error;
        fn poll_frame(mut self:Pin<&mut Self>,_:&mut Context<'_>)->Poll<Option<Result<Frame<Bytes>,io::Error>>> {Poll::Ready(self.0.pop_front())}
    }
    fn script(with_error:bool)->Body {
        let mut frames=VecDeque::new();
        frames.push_back(Ok(Frame::data(Bytes::from_static(b"first"))));
        frames.push_back(Ok(Frame::data(Bytes::from_static(b"second"))));
        if with_error {frames.push_back(Err(io::Error::other("synthetic-stream-error")));}
        else {let mut trailers=HeaderMap::new();trailers.insert("x-fixture",HeaderValue::from_static("trailer"));frames.push_back(Ok(Frame::trailers(trailers)));}
        Body::new(Script(frames))
    }
    async fn frames(mut body:Body)->Vec<String> {
        let mut seen=Vec::new();
        while let Some(next)=poll_fn(|cx|Pin::new(&mut body).poll_frame(cx)).await {
            match next {
                Ok(f) if f.is_data()=>seen.push(format!("data:{}",String::from_utf8_lossy(f.data_ref().unwrap()))),
                Ok(f) if f.is_trailers()=>seen.push(format!("trailer:{}",f.trailers_ref().unwrap()["x-fixture"].to_str().unwrap())),
                Ok(_)=>panic!("unexpected frame"),
                Err(e)=>seen.push(format!("error:{e}")),
            }
        }
        seen
    }
    fn tapped(body:Body, max:usize)->(Body,SharedCapture) {
        let capture=Arc::new(Mutex::new(Capture::default()));
        (Body::new(Tap{inner:body,capture:capture.clone(),max,on_drop:None}),capture)
    }
    #[tokio::test]
    async fn request_and_response_frames_trailers_and_error_are_unchanged() {
        // The same Tap is used for both directions; compare raw frame order,
        // bytes, trailer and error against an unwrapped equivalent in each.
        for _direction in ["request","response"] {
            for error in [false,true] {
                let expected=frames(script(error)).await;
                let (body,capture)=tapped(script(error),32768);
                assert_eq!(frames(body).await,expected);
                let c=capture.lock().unwrap();
                assert_eq!(c.bytes,b"firstsecond");
                assert_eq!(c.failed,error);
            }
        }
    }
    #[tokio::test]
    async fn observer_passes_oversize_unchanged_and_invalidates_trace() {
        let dir=tempfile::tempdir().unwrap(); let trace=Trace::new(dir.path());
        let app=Router::new().route("/api/v1/tenants/t/human-board/native/read",post(|body:Body| async move {
            let bytes=axum::body::to_bytes(body,usize::MAX).await.unwrap();
            assert_eq!(bytes.len(),32769);
            (StatusCode::OK,[("content-type","application/json")],"{}")
        })).layer(axum::middleware::from_fn_with_state(trace.clone(),observe));
        let response=app.oneshot(Request::builder().method("POST").uri("/api/v1/tenants/t/human-board/native/read").header("content-type","application/json").body(Body::from(vec![b'x';32769])).unwrap()).await.unwrap();
        assert_eq!(response.status(),StatusCode::OK);
        assert_eq!(axum::body::to_bytes(response.into_body(),1024).await.unwrap(),"{}");
        assert!(!trace.clean()); assert!(dir.path().join("http-trace-invalid").is_file());
    }
    #[tokio::test]
    async fn response_oversize_and_malformed_success_invalidate_trace() {
        for response_body in [vec![b'x';MAX_RESPONSE+1],b"not-json".to_vec()] {
            let dir=tempfile::tempdir().unwrap(); let trace=Trace::new(dir.path());
            let bytes=response_body.clone();
            let app=Router::new().route("/api/v1/tenants/t/human-board/native/read",post(move |body:Body| {let bytes=bytes.clone();async move {
                let _=axum::body::to_bytes(body,32768).await.unwrap();
                (StatusCode::OK,[("content-type","application/json")],bytes)
            }})).layer(axum::middleware::from_fn_with_state(trace.clone(),observe));
            let response=app.oneshot(Request::builder().method("POST").uri("/api/v1/tenants/t/human-board/native/read").header("content-type","application/json").body(Body::from("{}" )).unwrap()).await.unwrap();
            assert_eq!(response.status(),StatusCode::OK);
            assert_eq!(axum::body::to_bytes(response.into_body(),MAX_RESPONSE+1024).await.unwrap(),response_body);
            assert!(!trace.clean()); assert!(dir.path().join("http-trace-invalid").is_file());
        }
    }
    #[test]
    fn trace_record_limit_and_write_error_fail_closed_for_evidence() {
        let dir=tempfile::tempdir().unwrap(); let trace=Trace::new(dir.path());
        {let mut s=trace.0.lock().unwrap();s.records=MAX_RECORDS;}
        trace.write(json!({"event":"synthetic"})); assert!(!trace.clean());
        assert!(dir.path().join("http-trace-invalid").is_file());
        let second=tempfile::tempdir().unwrap(); let trace=Trace::new(second.path());
        // A read-only file descriptor deterministically makes the write fail.
        {let mut s=trace.0.lock().unwrap();s.file=std::fs::File::open(second.path().join("http-trace.jsonl")).unwrap();}
        trace.write(json!({"event":"synthetic"})); assert!(!trace.clean());
        assert!(second.path().join("http-trace-invalid").is_file());
    }
    #[test]
    fn node_id_and_opaque_metadata_survive_but_nested_payload_does_not() {
        let node=format!("ed25519:{}","ab".repeat(32));
        let value=select(Some(json!({"nodeId":node,"sessionRef":"opaque:session/ref","answer":{"text":"do-not-record"},"payloadHash":"ab".repeat(32)})), &["nodeId","sessionRef","answer","payloadHash"]);
        assert_eq!(value["nodeId"],node); assert_eq!(value["sessionRef"],"opaque:session/ref");
        assert!(value.get("answer").is_none());
    }
}
