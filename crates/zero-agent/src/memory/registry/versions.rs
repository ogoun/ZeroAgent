//! Version identities are supplied by Knowledge. Never interpolate a free-form
//! version or a user-supplied entry id into a file name or an API request.
use super::*;

#[derive(Clone, Debug)]
pub(super) struct Origin {
    pub id: String,
    pub rev: i64,
}

fn identifier(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| {
            s.len() == 26
                && s.bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        })
        .ok_or(BAD)
}

impl Tool {
    pub(super) fn version(&self) -> String {
        format!("{}.0.0", self.major)
    }

    pub(super) fn replace(&mut self, old: &Tool) -> Result<()> {
        if old.name != self.name || self.steps == old.steps {
            return Err(BAD);
        }
        self.previous = Some(old.origin.as_ref().ok_or(BAD)?.id.clone());
        self.major = old.major.checked_add(1).ok_or(BAD)?;
        Ok(())
    }

    pub(super) fn load_version(&mut self, row: &Value) -> Result<()> {
        let version = row["data"]["tool"]["version"].as_str().ok_or(BAD)?;
        self.major = version
            .strip_suffix(".0.0")
            .ok_or(BAD)?
            .parse()
            .map_err(|_| BAD)?;
        if self.major == 0 || version != self.version() {
            return Err(BAD);
        }
        let id = identifier(&row["id"])?;
        let rev = row["rev"].as_i64().filter(|&v| v > 0).ok_or(BAD)?;
        self.origin = Some(Origin {
            id: id.to_owned(),
            rev,
        });
        if self.major > 1 {
            let prev = identifier(&row["supersedes_id"])?;
            if prev == id {
                return Err(BAD);
            }
            self.previous = Some(prev.to_owned());
        } else if !row["supersedes_id"].is_null() {
            return Err(BAD);
        }
        Ok(())
    }

    fn predecessor(&self, row: &Value) -> Result<Self> {
        let origin = self.origin.as_ref().ok_or(BAD)?;
        if row["status"] != "superseded"
            || row["superseded_by_id"] != origin.id
            || identifier(&row["id"])? != self.previous.as_deref().ok_or(BAD)?
        {
            return Err(BAD);
        }
        let prior = Self::validated(row)?;
        if prior.name != self.name || prior.major.checked_add(1) != Some(self.major) {
            return Err(BAD);
        }
        Ok(prior)
    }

    pub(super) fn card(&self) -> Value {
        json!({"name":self.name,"version":self.version(),"verified":self.verified_at,
            "description":self.describe(),"pin":self.pin(),"operations":self.operations(),
            "steps":self.steps,"has_previous":self.previous.is_some()})
    }
}

pub(super) async fn history(client: &ZamClient, mut tool: Tool) -> Result<Value> {
    let deadline = tokio::time::Instant::now() + LIMIT;
    let mut rows = Vec::new();
    while let Some(previous) = &tool.previous {
        if rows.len() >= 100 {
            break;
        }
        let path = format!("/api/v1/entries/{previous}");
        let entry =
            tokio::time::timeout_at(deadline, client.get_json(&path, &Ctx::default(), LIMIT))
                .await
                .map_err(|_| ACCESS)?
                .map_err(|_| ACCESS)?;
        tool = tool.predecessor(&entry)?;
        rows.push(tool.card());
    }
    Ok(json!({"rows":rows,"more":tool.previous.is_some()}))
}

pub(super) async fn publish(
    checked: &ZamClient,
    tool: &Tool,
    prior: Option<&Tool>,
) -> Result<bool> {
    let mut entry = tool.entry();
    let (path, key, rev) = if let Some(old) = prior {
        let origin = old.origin.as_ref().ok_or(BAD)?;
        entry.as_object_mut().ok_or(BAD)?.remove("scope");
        (
            format!("/api/v1/entries/{}/supersede", origin.id),
            format!("bfg-utility-update-{}-{}", origin.id, origin.rev),
            Some(origin.rev),
        )
    } else {
        (
            ENTRIES.to_owned(),
            format!("bfg-utility-{}-{}", tool.name, tool.version()),
            None,
        )
    };
    let sent = checked
        .send_json(
            Method::POST,
            &path,
            &entry,
            &Ctx::default(),
            Some(&key),
            rev,
            LIMIT,
        )
        .await;
    Ok(sent.is_ok()
        && catalog(checked).await.is_ok_and(|all| {
            all.iter()
                .any(|t| t.name == tool.name && t.entry() == tool.entry())
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: &str = "01MA0000000000000000000001";
    const B: &str = "01MA0000000000000000000002";

    fn row(tool: &Tool, id: &str) -> Value {
        let mut row = tool.entry();
        row["id"] = json!(id);
        row["rev"] = json!(1);
        row["status"] = json!("active");
        row["supersedes_id"] = json!(tool.previous);
        row
    }

    #[test]
    fn replacement_keeps_the_old_program_and_pins_the_revision() {
        let first = Tool::new("tidy", vec![Step::Trim], "2026-12-19").unwrap();
        let mut old = row(&first, A);
        let before = Tool::from_entry(&old).unwrap();
        let mut next = Tool::new("tidy", vec![Step::Sort], "2026-12-20").unwrap();
        next.replace(&before).unwrap();
        assert_eq!(next.version(), "2.0.0");
        assert_ne!(before.pin(), next.pin());
        assert_eq!(next.entry()["data"]["tool"]["supersedes"], A);
        let mut updated = row(&next, B);
        let current = Tool::from_entry(&updated).unwrap();
        old["rev"] = json!(2);
        assert_ne!(Tool::from_entry(&old).unwrap().pin(), before.pin());
        old["status"] = json!("superseded");
        old["superseded_by_id"] = json!(B);
        assert!(Tool::from_entry(&old).is_err());
        assert_eq!(current.predecessor(&old).unwrap().source(), first.source());
        old["superseded_by_id"] = json!(A);
        assert!(current.predecessor(&old).is_err());
        updated["supersedes_id"] = Value::Null;
        assert!(Tool::from_entry(&updated).is_err());
    }

    #[test]
    fn only_a_canonical_version_and_local_identifier_can_enter_a_path() {
        let first = Tool::new("tidy", vec![Step::Trim], "2026-12-19").unwrap();
        for invalid in ["0.0.0", "01.0.0", "1.1.0", "1.0.0/../x", "2.0.0", ""] {
            let mut item = row(&first, A);
            item["data"]["tool"]["version"] = json!(invalid);
            assert!(Tool::from_entry(&item).is_err());
        }
        let mut item = row(&first, "../another");
        assert!(Tool::from_entry(&item).is_err());
        item["id"] = json!(A);
        item["rev"] = json!(0);
        assert!(Tool::from_entry(&item).is_err());
    }
}
