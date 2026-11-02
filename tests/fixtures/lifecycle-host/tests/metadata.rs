//! Actual checked delayed requests; no native row operation substitutes for dispatch.
use fipe::value::{Reason, Value};
use fipe_lifecycle_host_proof::{data::*, work::*};
fn grants() -> DataGrants { DataGrants { schema: true, read: true, write: true, atomic: true } }
fn setup(limits: DataLimits) -> (SharedRecord, GrantControl, Context, Host) {
    let record = SharedRecord::new([2, 7], limits).unwrap();
    let (attachment, control) = record.attach(grants()).unwrap();
    let mut host = Host::with_limits(Limits::default()).unwrap();
    host.register_data("r", attachment).unwrap();
    (record, control, Context::default(), host)
}
fn start(c: &mut Context, h: &mut Host, source: &str, input: Option<Value>) -> (Execution, Progress) {
    let checked = c.prepare(source).unwrap(); c.execute(h, &checked, input).unwrap()
}
fn done(p: Progress) -> Value { match p { Progress::Done(Ok(v)) => v, _ => panic!("expected value") } }
fn fault(p: Progress, text: &str) { let Progress::Done(Err(f)) = p else { panic!("expected {text}") }; assert_eq!(f.reason, Reason::Host(text.into())); }
fn pending(c: &mut Context, h: &mut Host, source: &str, input: Option<Value>) -> (Execution, MetadataTicket) {
    let (e, p) = start(c,h,source,input); let Progress::Metadata(t) = p else { panic!("expected metadata") }; (e,t)
}
fn request(c: &mut Context, h: &mut Host) -> (Execution, MetadataTicket) { pending(c,h,"data.read_schema (data.request_schema (data.record \"r\")) \"counter\"",None) }
fn publish(e: &mut Execution, h: &mut Host, reply: MetadataReply) -> Progress {
    match e.publish_metadata(h,reply) { Ok(p) => p, Err(e) => panic!("publish: {:?}", e.error()) }
}
fn run(c: &mut Context, h: &mut Host, source: &str) -> Value { done(start(c,h,source,None).1) }
#[test]
fn actual_delayed_schema_preserves_site_and_copies_once_before_row_read() {
    let (r,_,mut c,mut h)=setup(DataLimits::default());
    let before=r.status().unwrap();let (mut e,t)=request(&mut c,&mut h);
    let reply=e.take_metadata_reply(&h,&t).unwrap();let snapshot=reply.snapshot().clone();
    assert_eq!(reply.kind(),MetadataKind::Schema);assert!(reply.field().is_none());
    assert!(reply.site().source.contains("data.request_schema"));
    assert_eq!(reply.universal_positive(),Err(MetadataError::Unknown));
    assert_eq!(e.take_metadata_reply(&h,&t).err(),Some(MetadataError::AlreadyTaken));
    let copied=r.status().unwrap();assert_eq!(copied.successful_reads(),before.successful_reads());
    assert!(copied.accounting().committed(Dimension::CopiedBytes)>before.accounting().committed(Dimension::CopiedBytes));
    assert_eq!(done(publish(&mut e,&mut h,reply)),Value::Int(2));
    assert_eq!(r.status().unwrap().successful_reads(),1);assert_eq!(snapshot.fields()[0].offset,0);
}
#[test]
fn actual_reorder_and_binding_replacement_reject_old_reply_at_original_call() {
    for binding in [false,true] {
        let (r,_,mut c,mut h)=setup(DataLimits::default());let (mut e,t)=request(&mut c,&mut h);
        let reply=e.take_metadata_reply(&h,&t).unwrap();let history=reply.snapshot().clone();
        let replacement=SharedRecord::new([91,17],DataLimits::default()).unwrap();
        if binding { h.replace_data("r",replacement.attach(grants()).unwrap().0).unwrap(); }
        else { r.reorder(FieldOrder::TagCounter).unwrap(); }
        let Progress::Done(Err(f))=publish(&mut e,&mut h,reply) else { panic!("stale") };
        assert_eq!(f.reason,Reason::Host("Stale".into()));assert_eq!(f.span,history.site().span);
        assert_eq!(r.status().unwrap().successful_reads(),0);assert_eq!(replacement.status().unwrap().successful_reads(),0);
        assert_eq!(history.fields()[0].offset,0);
        let (mut fresh,t)=request(&mut c,&mut h);let reply=fresh.take_metadata_reply(&h,&t).unwrap();
        assert_eq!(done(publish(&mut fresh,&mut h,reply)),Value::Int(if binding {91}else{2}));
    }
}
#[test]
fn swapped_replies_are_recoverable_and_two_original_executions_finish() {
    let (r,_,mut c,mut h)=setup(DataLimits::default());let (mut a,ta)=request(&mut c,&mut h);let (mut b,tb)=request(&mut c,&mut h);
    assert_eq!(a.take_metadata_reply(&h,&tb).err(),Some(MetadataError::Association));
    let ra=a.take_metadata_reply(&h,&ta).unwrap();let rb=b.take_metadata_reply(&h,&tb).unwrap();
    let err=match b.publish_metadata(&mut h,ra) { Err(e)=>e,Ok(_)=>panic!("foreign reply") };
    assert_eq!(err.error(),&MetadataError::Association);assert_eq!(r.status().unwrap().successful_reads(),0);
    assert_eq!(done(publish(&mut b,&mut h,rb)),Value::Int(2));assert_eq!(done(publish(&mut a,&mut h,err.into_reply())),Value::Int(2));
}
#[test]
fn field_metadata_reuses_full_table_without_views_and_preserves_modes() {
    let (r,control,mut c,mut h)=setup(DataLimits::default());
    control.set(DataGrants {schema:true,read:true,..DataGrants::default()}).unwrap();
    let fields:Vec<_>=(0..4).map(|_|run(&mut c,&mut h,"data.field (data.record \"r\") \"counter\"")).collect();
    let before=r.status().unwrap().accounting().live(Dimension::Views);
    control.set(grants()).unwrap();let (mut e,t)=pending(&mut c,&mut h,"data.request_field",Some(fields[0].clone()));
    let reply=e.take_metadata_reply(&h,&t).unwrap();assert_eq!(reply.field().unwrap().id,FieldId::Counter);
    let reused=done(publish(&mut e,&mut h,reply));assert_eq!(reused,fields[0]);
    assert_eq!(r.status().unwrap().accounting().live(Dimension::Views),before);
    fault(start(&mut c,&mut h,"f => data.write f 9",Some(reused)).1,"Denied");
    fault(start(&mut c,&mut h,"data.field (data.record \"r\") \"counter\"",None).1,"Budget(Views)");
}
#[test]
fn schema_data_history_survives_write_but_strict_field_reply_is_stale() {
    for field in [false,true] {
        let (r,_,mut c,mut h)=setup(DataLimits::default());
        let v=run(&mut c,&mut h,"data.field (data.record \"r\") \"counter\"");
        let (mut e,t)=if field {pending(&mut c,&mut h,"f => data.read (data.request_field f)",Some(v))}else{request(&mut c,&mut h)};
        let reply=e.take_metadata_reply(&h,&t).unwrap();let old=reply.snapshot().observed_data_revision();
        let scalar=run(&mut c,&mut h,"data.get (data.record \"r\")");
        run(&mut c,&mut h,"data.set (data.record \"r\") 9");assert_eq!(scalar,Value::Int(2));
        assert!(r.status().unwrap().data_revision()>old);
        if field {fault(publish(&mut e,&mut h,reply),"Stale");}else{assert_eq!(done(publish(&mut e,&mut h,reply)),Value::Int(9));}
    }
}
#[test]
fn schema_rights_service_close_and_source_failures_are_distinct() {
    for expected in ["Denied","Unavailable","Closed","Stale"] {
        let (r,control,mut c,mut h)=setup(DataLimits::default());let (mut e,t)=request(&mut c,&mut h);let reply=e.take_metadata_reply(&h,&t).unwrap();
        let history=reply.snapshot().clone();
        match expected {"Denied"=>control.set(DataGrants::default()).unwrap(),"Unavailable"=>h.set_metadata_available(false),"Closed"=>r.close().unwrap(),_=>r.replace([91,17]).unwrap()}
        fault(publish(&mut e,&mut h,reply),expected);assert_eq!(r.status().unwrap().successful_reads(),0);assert_eq!(history.fields()[0].name,"counter");
    }
    let (r,_,mut c,mut h)=setup(DataLimits::default());h.set_metadata_available(false);
    fault(start(&mut c,&mut h,"data.request_schema (data.record \"r\")",None).1,"Unavailable");
    run(&mut c,&mut h,"data.schema (data.record \"r\")");assert_eq!(r.status().unwrap().successful_reads(),0);
}
#[test]
fn cancellation_and_reset_release_pending_but_keep_exported_history() {
    for reset in [false,true] {
        let (r,_,mut c,mut h)=setup(DataLimits::default());let (mut e,t)=request(&mut c,&mut h);let reply=e.take_metadata_reply(&h,&t).unwrap();
        if reset {c.reset(&mut h).unwrap();}else{fault(e.cancel_metadata(&mut h,&t).unwrap(),"Cancelled");}
        let error=match e.publish_metadata(&mut h,reply) {Err(e)=>e,Ok(_)=>panic!("late reply")};assert_eq!(error.error(),&MetadataError::Association);
        let reply=error.into_reply();assert_eq!(reply.snapshot().fields()[0].name,"counter");
        let cumulative=r.status().unwrap().accounting().committed(Dimension::CopiedBytes);
        drop(reply);assert_eq!(r.status().unwrap().accounting().live(Dimension::CopyBytes),0);assert_eq!(r.status().unwrap().accounting().committed(Dimension::CopiedBytes),cumulative);
        let (mut fresh,t)=request(&mut c,&mut h);let reply=fresh.take_metadata_reply(&h,&t).unwrap();assert_eq!(done(publish(&mut fresh,&mut h,reply)),Value::Int(2));
    }
}
#[test]
fn pending_and_schema_capacity_reservations_include_synchronous_admission() {
    let (_,_,mut c,mut h)=setup(DataLimits::default());let mut pending_requests=Vec::new();
    for _ in 0..4 {pending_requests.push(request(&mut c,&mut h));}
    fault(start(&mut c,&mut h,"data.request_schema (data.record \"r\")",None).1,"Profile");
    fault(start(&mut c,&mut h,"data.schema (data.record \"r\")",None).1,"Profile");
    let (mut e,t)=pending_requests.pop().unwrap();fault(e.cancel_metadata(&mut h,&t).unwrap(),"Cancelled");
    run(&mut c,&mut h,"data.schema (data.record \"r\")");
}
#[test]
fn dropped_reply_does_not_answer_and_execution_drop_releases_prepared_copy() {
    let (r,_,mut c,mut h)=setup(DataLimits::default());let (mut e,t)=request(&mut c,&mut h);
    drop(e.take_metadata_reply(&h,&t).unwrap());assert_eq!(r.status().unwrap().accounting().live(Dimension::CopyBytes),0);
    assert_eq!(e.take_metadata_reply(&h,&t).err(),Some(MetadataError::AlreadyTaken));fault(e.cancel_metadata(&mut h,&t).unwrap(),"Cancelled");
    let (e,t)=request(&mut c,&mut h);drop(t);assert!(r.status().unwrap().accounting().live(Dimension::CopyBytes)>0);drop(e);assert_eq!(r.status().unwrap().accounting().live(Dimension::CopyBytes),0);
}
#[test]
fn scope_publish_only_queues_and_drive_revalidates_actual_reorder() {
    let (r,_,mut c,mut h)=setup(DataLimits::default());let mut scope=h.scope(Limits::default()).unwrap();
    let checked=c.prepare("data.read_schema (data.request_schema (data.record \"r\")) \"counter\"").unwrap();
    let (task,_)=scope.execute(&mut c,&mut h,&checked,None,OperationOptions::None).unwrap();
    let ticket=loop {if let Ok(t)=scope.metadata_ticket(&h,&task){break t;}scope.drive(&mut h).unwrap();};
    let reply=scope.take_metadata_reply(&h,&task,&ticket).unwrap();
    assert!(matches!(scope.publish_metadata(&mut h,&task,reply),Ok(ScopedProgress::Waiting)));
    assert_eq!(r.status().unwrap().successful_reads(),0);r.reorder(FieldOrder::TagCounter).unwrap();
    loop {match scope.observe(&mut h,&task).unwrap(){ScopedProgress::Done(report)=>{let TaskEnd::Fault{fault,..}=report.end else{panic!("stale")};assert_eq!(fault.reason,Reason::Host("Stale".into()));break;},_=>{}}}
    assert_eq!(r.status().unwrap().successful_reads(),0);
}
