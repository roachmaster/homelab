use super::*;

struct FakeGit {
    verified: Option<String>,
}

impl SourceGitPort for FakeGit {
    fn git(&mut self, _repository: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
        if args[0] == "for-each-ref" {
            return Ok(match &self.verified {
                Some(head) => format!("{VERIFIED_REF} {head}\n").into_bytes(),
                None => Vec::new(),
            });
        }
        // rev-parse: echo the requested head back as the
        // resolved commit.
        let head = args[2].trim_end_matches("^{commit}");
        if head == "HEAD" {
            return Ok(format!("{}\n", "c".repeat(40)).into_bytes());
        }
        Ok(format!("{head}\n").into_bytes())
    }
}

struct FakeStore {
    revisions: BTreeMap<String, String>,
}

impl ProjectRevisionsPort for FakeStore {
    fn project_revisions(&mut self) -> Result<BTreeMap<String, String>, String> {
        Ok(self.revisions.clone())
    }
}

#[test]
fn projects_resolve_head_and_verified() {
    let head = "a".repeat(40);
    let mut provider = SelectedSourceRevisionProvider {
        projects: vec![
            ("homelab".to_string(), PathBuf::from("/srv/homelab")),
            ("other".to_string(), PathBuf::from("/srv/other")),
        ],
        autonomous_projects: vec!["homelab".to_string()],
        store: Box::new(FakeStore {
            revisions: BTreeMap::from([("homelab".to_string(), head.clone())]),
        }),
        git: Box::new(FakeGit {
            verified: Some(head.clone()),
        }),
    };
    let result = provider.projects().unwrap();
    assert_eq!(result[0]["base_revision"], json!(head));
    assert_eq!(result[1]["base_revision"], json!("c".repeat(40)));
}

#[test]
fn mismatched_verified_ref_is_the_fixed_error() {
    let mut provider = SelectedSourceRevisionProvider {
        projects: vec![("homelab".to_string(), PathBuf::from("/srv/homelab"))],
        autonomous_projects: vec!["homelab".to_string()],
        store: Box::new(FakeStore {
            revisions: BTreeMap::from([("homelab".to_string(), "a".repeat(40))]),
        }),
        git: Box::new(FakeGit {
            verified: Some("b".repeat(40)),
        }),
    };
    assert_eq!(provider.projects(), Err(SourceRevisionError));
}
