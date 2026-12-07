use super::*;
use crate::work_error::WorkError;

use super::fixtures::headers;

#[test]
fn destination_parses_and_validates_extensions() {
    let (route, versions) = destination(&headers("ide.work.submit")).expect("route");
    assert_eq!(route, WorkDestination::Submit);
    assert_eq!(versions, ExtensionVersions::default());
    assert!(handles(&headers("ide.work.get")));
    assert!(!handles(&headers("ide.jenkins.emit")));

    let mut bad = headers("ide.work.submit");
    bad.push(("Forge-Delivery-Version".to_string(), "2".to_string()));
    assert!(destination(&bad).is_err());
    let mut good = headers("ide.work.submit");
    good.push(("Forge-Delivery-Version".to_string(), "1".to_string()));
    let (_, versions) = destination(&good).expect("route");
    assert_eq!(versions.delivery, Some(1));

    let name = "Forge-Defect-Metadata-Version".to_string();
    good.push((name.clone(), "1".to_string()));
    assert_eq!(destination(&good).unwrap().1.defect_metadata, Some(1));
    good.push((name.clone(), "1".to_string()));
    assert!(destination(&good).is_err());
    let mut unknown = headers("ide.work.get");
    unknown.push((name, "2".to_string()));
    assert!(destination(&unknown).is_err());

    let mut extra = headers("ide.work.submit");
    extra.push(("Forge-Other".to_string(), "1".to_string()));
    assert!(destination(&extra).is_err());
    assert!(matches!(
        destination(&headers("ide.work.bogus")),
        Err(WorkError::Rejected { status: 404, .. })
    ));
}
