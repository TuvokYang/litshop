//! Interpret Zotero item URI identity only against the immutable import snapshot.
//! Source account/group IDs are transient lookup data, never written to native
//! relation metadata. Unknown/mismatched scopes fail closed.
use super::{column, table};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Scopes {
    modern: bool,
    personal: Option<i64>,
    groups: BTreeMap<i64, i64>,
    account: Option<String>,
    local_key: Option<String>,
}
impl Scopes {
    pub(crate) fn read(conn: &Connection) -> Result<Self> {
        let mut s = Self::default();
        if table(conn, "libraries")? {
            let type_col = if column(conn, "libraries", "type")? {
                Some("type")
            } else if column(conn, "libraries", "libraryType")? {
                Some("libraryType")
            } else {
                None
            };
            if let Some(type_col) = type_col {
                s.modern = true;
                let mut stmt = conn.prepare(&format!(
                    "SELECT libraryID FROM libraries WHERE {type_col}='user' ORDER BY libraryID"
                ))?;
                let ids = stmt
                    .query_map([], |r| r.get::<_, i64>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                if ids.len() == 1 {
                    s.personal = Some(ids[0]);
                }
            }
        }
        if table(conn, "groups")?
            && column(conn, "groups", "groupID")?
            && column(conn, "groups", "libraryID")?
        {
            let mut stmt = conn.prepare("SELECT groupID,coalesce(libraryID,0) FROM groups")?;
            s.groups = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
        }
        if table(conn, "settings")?
            && column(conn, "settings", "setting")?
            && column(conn, "settings", "key")?
            && column(conn, "settings", "value")?
        {
            let account = |key: &str| -> Result<Option<String>> {
                Ok(conn.query_row("SELECT CAST(value AS TEXT) FROM settings WHERE setting='account' AND key=?1",
                    [key],|r|r.get::<_,Option<String>>(0)).optional()?.flatten().filter(|s|!s.is_empty()))
            };
            s.account = account("userID")?;
            s.local_key = account("localUserKey")?;
        }
        Ok(s)
    }
    fn personal(&self, source_library: i64) -> Option<i64> {
        if self.modern {
            self.personal
        } else {
            Some(source_library)
        }
    }

    // A portable manuscript has no trusted implicit source library. Require
    // the exact local account/group mapping in the supplied snapshot instead
    // of the old-library fallback used for embedded notes during import.
    pub(crate) fn document_target(&self, uri: &str) -> Option<(i64, String)> {
        if !self.modern || uri.contains(['?', '#']) || uri.starts_with("zotero://") {
            return None;
        }
        let result = self.target(uri, 0)?;
        if result["scope_status"] != "resolved_local_scope" {
            return None;
        }
        Some((result["legacy_library_id"].as_i64()?, result["legacy_item_key"].as_str()?.to_owned()))
    }

    /// Recognized Zotero item/link paths only, with exact scope and path
    /// segments. Arbitrary external URLs are never passed through this parser.
    pub(crate) fn target(&self, uri: &str, source_library: i64) -> Option<Value> {
        if uri.len() > 16 * 1024 || uri.chars().any(char::is_control) {
            return Some(json!({"scope_status":"invalid_source_locator"}));
        }
        let clean = uri.split('#').next()?;
        let (path, query) = clean.split_once('?').unwrap_or((clean, ""));
        let (segments, local_command) = if let Some(path) = path.strip_prefix("zotero://") {
            let parts = path.split('/').collect::<Vec<_>>();
            if !matches!(parts.first().copied(), Some("select" | "open-pdf" | "open")) {
                return Some(json!({"scope_status":"unrecognized_zotero_path"}));
            }
            (parts[1..].to_vec(), Some(parts[0]))
        } else {
            let path = [
                "http://zotero.org/",
                "https://zotero.org/",
                "http://api.zotero.org/",
                "https://api.zotero.org/",
            ]
            .iter()
            .find_map(|prefix| path.strip_prefix(*prefix))?;
            // Recognized Zotero domains may also contain general web pages;
            // these remain external URLs, not item identity.
            if !path.starts_with("users/") && !path.starts_with("groups/") {
                return None;
            }
            (path.split('/').collect::<Vec<_>>(), None)
        };
        let (scope, key) = match segments.as_slice() {
            ["library", "items", key] if local_command.is_some() => {
                (self.personal(source_library), *key)
            }
            ["groups", group, "items", key] => (
                group
                    .parse::<i64>()
                    .ok()
                    .and_then(|g| self.groups.get(&g).copied()),
                *key,
            ),
            ["users", "local", user, "items", key] if local_command.is_none() => {
                let known = self.local_key.as_deref();
                let match_key = known == Some(*user) || (!self.modern && known.is_none());
                (
                    match_key.then(|| self.personal(source_library)).flatten(),
                    *key,
                )
            }
            ["users", user, "items", key] if local_command.is_none() => {
                let known = self.account.as_deref();
                // Old databases without a reliable local account/library table
                // can only resolve a unique key in the source's own library.
                let match_key = known == Some(*user) || (!self.modern && known.is_none());
                (
                    match_key.then(|| self.personal(source_library)).flatten(),
                    *key,
                )
            }
            _ => return Some(json!({"scope_status":"unrecognized_zotero_path"})),
        };
        if !valid_key(key) {
            return Some(json!({"scope_status":"invalid_item_key"}));
        }
        let mut result = json!({"legacy_item_key":key,"legacy_library_id":scope,
            "scope_status":if scope.is_some(){"resolved_local_scope"} else {"unavailable_or_different_scope"}});
        // Zotero's open-pdf URI can reference a page and exact annotation key.
        // Never resolve an annotation that belongs to another attachment.
        if local_command == Some("open-pdf") {
            let mut page = None;
            let mut annotation = None;
            let mut page_seen = false;
            let mut annotation_seen = false;
            for pair in query.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    match k {
                        "page" if !page_seen => {
                            page_seen = true;
                            page = v.parse::<u32>().ok().filter(|x| *x > 0);
                        }
                        "annotation" if !annotation_seen => {
                            annotation_seen = true;
                            annotation = valid_key(v).then_some(v);
                        }
                        "page" | "annotation" => {
                            return Some(
                                json!({"legacy_item_key":key,"legacy_library_id":scope,"scope_status":"ambiguous_source_locator"}),
                            )
                        }
                        _ => {}
                    }
                }
            }
            if page_seen && page.is_none() || annotation_seen && annotation.is_none() {
                result["scope_status"] = json!("invalid_source_locator");
            }
            if let Some(page) = page {
                result["page"] = json!(page);
            }
            if let Some(annotation) = annotation {
                result["legacy_attachment_key"] = json!(key);
                result["legacy_item_key"] = json!(annotation);
            } else {
                result["expected_kind"] = json!("attachment");
            }
        }
        Some(result)
    }
    pub(crate) fn relation(&self, value: &mut Value, source_library: i64) {
        if let Some(uri) = value["unresolved_legacy_target"].as_str() {
            let target = self
                .target(uri, source_library)
                .unwrap_or_else(|| json!({"external_uri":uri}));
            value["unresolved_legacy_target"] = target;
        }
    }
}
fn valid_key(s: &str) -> bool {
    s.len() == 8 && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_scope_never_guesses_other_account_or_group() -> Result<()> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch("CREATE TABLE libraries(libraryID INTEGER,type TEXT);INSERT INTO libraries VALUES(1,'user'),(2,'group');
            CREATE TABLE settings(setting TEXT,key TEXT,value);INSERT INTO settings VALUES('account','userID',42),('account','localUserKey','LOCALKEY');
            CREATE TABLE groups(groupID INTEGER,libraryID INTEGER);INSERT INTO groups VALUES(123,2)")?;
        let s = Scopes::read(&conn)?;
        assert_eq!(
            s.target("https://zotero.org/users/42/items/KEY00001", 1)
                .unwrap()["legacy_library_id"],
            1
        );
        assert_eq!(
            s.target("https://zotero.org/users/local/LOCALKEY/items/KEY00001", 1)
                .unwrap()["legacy_library_id"],
            1
        );
        assert!(s
            .target("https://zotero.org/users/43/items/KEY00001", 1)
            .unwrap()["legacy_library_id"]
            .is_null());
        assert_eq!(
            s.target("zotero://select/groups/123/items/KEY00001", 1)
                .unwrap()["legacy_library_id"],
            2
        );
        assert!(s
            .target("zotero://select/groups/456/items/KEY00001", 1)
            .unwrap()["legacy_library_id"]
            .is_null());
        assert!(s
            .target(
                "https://example.invalid/zotero.org/users/42/items/KEY00001",
                1
            )
            .is_none());
        let t = s
            .target(
                "zotero://open-pdf/groups/123/items/PDF00001?page=2&annotation=ANN00001",
                1,
            )
            .unwrap();
        assert_eq!(t["legacy_library_id"], 2);
        assert_eq!(t["legacy_attachment_key"], "PDF00001");
        assert_eq!(t["legacy_item_key"], "ANN00001");
        assert_eq!(t["page"], 2);
        assert!(!t.to_string().contains("123"));
        Ok(())
    }
}
