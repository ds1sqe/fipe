use super::*;

#[test]
fn operations_keep_the_original_pass_allowances() {
    let rows = [
        (Op::Time(TimeOp::MonotonicNow), Class::Delivery),
        (Op::Time(TimeOp::Elapsed), Class::Delivery),
        (Op::Time(TimeOp::WallNow), Class::Delivery),
        (Op::Time(TimeOp::Sleep), Class::Attempt),
        (Op::Work(WorkOp::File), Class::Inline),
        (Op::Work(WorkOp::Stream), Class::Inline),
        (Op::Work(WorkOp::View), Class::Inline),
        (Op::Work(WorkOp::StartRead), Class::Attempt),
        (Op::Work(WorkOp::StartStreamRead), Class::Attempt),
        (Op::Work(WorkOp::StartReadInto), Class::Attempt),
        (Op::Work(WorkOp::Wait), Class::Delivery),
        (Op::Data(DataOp::Record), Class::Delivery),
        (Op::Data(DataOp::Field), Class::Delivery),
        (Op::Data(DataOp::Read), Class::Delivery),
        (Op::Data(DataOp::Write), Class::Delivery),
        (Op::Data(DataOp::Schema), Class::Delivery),
        (Op::Data(DataOp::RequestSchema), Class::Delivery),
        (Op::Data(DataOp::RequestField), Class::Delivery),
        (Op::Data(DataOp::ReadSchema), Class::Delivery),
        (Op::Data(DataOp::Get), Class::Delivery),
        (Op::Data(DataOp::Set), Class::Delivery),
        (Op::Data(DataOp::Load), Class::Delivery),
        (Op::Data(DataOp::Store), Class::Delivery),
        (Op::Data(DataOp::FetchAdd), Class::Delivery),
    ];
    assert_eq!(rows.len(), Op::MEMBERS.len());
    for (op, class) in rows {
        assert_eq!(op.class(), class, "{op:?}");
        assert_eq!(Op::MEMBERS.iter().filter(|row| row.2 == op).count(), 1);
    }
    assert_eq!(Op::lookup("other", "start_read"), None);
    assert_eq!(Op::lookup("app.work", "unknown"), None);
}
