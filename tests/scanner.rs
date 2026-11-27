use std::path::Path;
use workflowlive::backlog::{discover_projects, scan_project};

fn fixture() -> workflowlive::backlog::Project {
    scan_project(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/EvidenceAtlas"))
}

#[test]
fn pilot_work_orders_and_readme_authority() {
    let p = fixture();
    let base = p.initiatives.iter().find(|i| i.id == "BASELINE").expect("BASELINE scanned");
    let ids: Vec<_> = base.work_orders.iter().map(|w| w.id.as_str()).collect();
    assert_eq!(ids, ["WO-00", "WO-A1", "WO-A2", "WO-A3", "WO-B1"]);
    assert!(base.active, "WO-B1 is PENDING, so BASELINE is active");
    let a3 = &base.work_orders[3];
    assert_eq!(a3.title, "Snapshot and Inspection");
    assert_eq!(a3.status_text.as_deref(), Some("Done (owner page check open)"), "README text shown verbatim");
    assert_eq!(a3.status_source, "readme");
    assert!(a3.terminal && a3.discrepancy.is_none());
    assert!(!base.work_orders[4].terminal);
}

#[test]
fn closed_and_archived_initiatives_are_not_active() {
    let p = fixture();
    assert!(p.initiatives.iter().all(|i| i.id != "OLD" && i.id != "_archive"), "archive never scanned");
    assert!(!p.initiatives.iter().find(|i| i.id == "FINISHED").unwrap().active);
}

#[test]
fn readme_wins_and_discrepancy_is_reported() {
    let p = fixture();
    let w = &p.initiatives.iter().find(|i| i.id == "DRIFT").unwrap().work_orders[0];
    assert_eq!(w.status.as_deref(), Some("PENDING"));
    assert!(!w.terminal);
    assert!(w.discrepancy.as_deref().unwrap().contains("DONE"));
}

#[test]
fn discovers_projects_with_backlogs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    assert_eq!(discover_projects(&root).len(), 1);
}
