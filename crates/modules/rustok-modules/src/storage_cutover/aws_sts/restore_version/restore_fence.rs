//! Canonical bridge from the offline writer-fence plan to live STS issuance.
use super::*;
use std::collections::BTreeSet;

const MAX_FENCE_PLAN: usize = 256 * 1024;
const MAX_BUCKET_POLICY: usize = 20 * 1024;

pub(super) struct ReviewedFence {
    plan: Value,
    digest: String,
}

// Python ensure_ascii and sorted compact Rust JSON agree on this subset.
fn portable(value: &Value) -> bool {
    fn printable(s: &str) -> bool {
        s.bytes().all(|b| (32..=126).contains(&b))
    }
    match value {
        Value::Null | Value::Bool(_) => true,
        Value::Number(n) => n.is_i64() || n.is_u64(),
        Value::String(s) => printable(s),
        Value::Array(a) => a.iter().all(portable),
        Value::Object(o) => o.iter().all(|(k, v)| printable(k) && portable(v)),
    }
}

fn exact_fields(value: &Value, fields: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|o| o.len() == fields.len() && fields.iter().all(|f| o.contains_key(*f)))
}

fn required(selection: &Value, role: &str, role_id: &str) -> Result<Vec<Value>, ArtifactDataError> {
    let id = |key: &str| -> Result<String, ArtifactDataError> {
        let raw = selection[key].as_str().ok_or_else(denied)?;
        let id = uuid::Uuid::parse_str(raw).map_err(|_| denied())?;
        if id.is_nil() || id.to_string() != raw {
            return Err(denied());
        }
        Ok(raw.to_owned())
    };
    let prefix = format!(
        "module-artifact-data/objects/tenants/{}/owners/{}/instances/{}/",
        id("tenant_id")?,
        id("data_owner_id")?,
        id("namespace_instance_id")?
    );
    let bucket = selection["target"]["bucket"].as_str().ok_or_else(denied)?;
    if !valid_bucket(bucket) {
        return Err(denied());
    }
    let bucket = format!("arn:aws:s3:::{bucket}");
    let resource = format!("{bucket}/{prefix}*");
    let sid = format!(
        "RusTokRestore{}",
        digest(canonical_json(&json!(prefix)).as_bytes())
            .strip_prefix("sha256:")
            .ok_or_else(denied)?
    );
    let cleanup = [
        "s3:DeleteObject",
        "s3:DeleteObjectVersion",
        "s3:AbortMultipartUpload",
    ];
    let read_and_cleanup = [
        "s3:GetObject",
        "s3:GetObjectVersion",
        "s3:GetObjectAttributes",
        "s3:GetObjectTagging",
        "s3:GetObjectVersionTagging",
        "s3:GetObjectVersionAttributes",
        "s3:ListMultipartUploadParts",
        "s3:DeleteObject",
        "s3:DeleteObjectVersion",
        "s3:AbortMultipartUpload",
    ];
    Ok(vec![
        json!({"Sid":format!("{sid}WriteDeny"),"Effect":"Deny","Principal":"*",
            "NotAction":read_and_cleanup,"Resource":resource}),
        json!({"Sid":format!("{sid}CleanupArnDeny"),"Effect":"Deny","Principal":"*",
            "Action":cleanup,"Resource":resource,"Condition":{"ArnNotEquals":{"aws:PrincipalArn":role}}}),
        json!({"Sid":format!("{sid}CleanupIdDeny"),"Effect":"Deny","Principal":"*",
            "Action":cleanup,"Resource":resource,"Condition":{"StringNotLike":{"aws:userid":format!("{role_id}:*")}}}),
        json!({"Sid":"RusTokRestoreBucketConfigurationDeny","Effect":"Deny","Principal":"*",
            "Action":["s3:PutLifecycleConfiguration","s3:PutReplicationConfiguration",
                "s3:PutBucketOwnershipControls","s3:PutBucketVersioning","s3:PutBucketObjectLockConfiguration"],
            "Resource":bucket}),
    ])
}

fn merge(previous: &Value, statements: Vec<Value>) -> Result<Value, ArtifactDataError> {
    let mut result = if previous.is_null() {
        json!({"Version":"2012-10-17","Statement":[]})
    } else {
        previous.clone()
    };
    if result["Version"] != "2012-10-17" {
        return Err(denied());
    }
    if result["Statement"].is_object() {
        let single = result["Statement"].clone();
        result["Statement"] = json!([single]);
    }
    let rows = result
        .get_mut("Statement")
        .and_then(Value::as_array_mut)
        .ok_or_else(denied)?;
    if rows.iter().any(|row| !row.is_object()) {
        return Err(denied());
    }
    let mut seen = BTreeSet::new();
    for row in rows.iter() {
        if let Some(sid) = row.get("Sid") {
            let sid = sid.as_str().ok_or_else(denied)?;
            if !seen.insert(sid.to_owned()) {
                return Err(denied());
            }
        }
    }
    for statement in statements {
        if let Some(found) = rows.iter().find(|row| row["Sid"] == statement["Sid"]) {
            if found != &statement {
                return Err(denied());
            }
        } else {
            rows.push(statement);
        }
    }
    if canonical_json(&result).len() > MAX_BUCKET_POLICY {
        return Err(denied());
    }
    Ok(result)
}

impl ReviewedFence {
    pub(super) fn new(plan: Value) -> Result<Self, ArtifactDataError> {
        if !portable(&plan)
            || !exact_fields(
                &plan,
                &[
                    "schema",
                    "selection",
                    "selection_sha256",
                    "cleanup_role",
                    "cleanup_identity",
                    "previous_policy",
                    "desired_policy",
                ],
            )
            || plan["schema"] != "rustok-aws-s3-restore-fence-v1"
        {
            return Err(denied());
        }
        let canonical = canonical_json(&plan);
        if canonical.len() > MAX_FENCE_PLAN {
            return Err(denied());
        }
        Ok(Self {
            digest: digest(canonical.as_bytes()),
            plan,
        })
    }
    pub(super) fn digest(&self) -> &str {
        &self.digest
    }
    pub(super) fn plan(&self) -> &Value {
        &self.plan
    }

    pub(super) fn verify(
        &self,
        attempt: &ArtifactDataRestoreVersionAttempt,
        role: &str,
        role_id: &str,
        trust: &Value,
        version_plan: &[u8],
    ) -> Result<(), ArtifactDataError> {
        let raw = std::str::from_utf8(version_plan).map_err(|_| denied())?;
        let version = strict_json(raw)?;
        let selection = &self.plan["selection"];
        if self.digest != attempt.fence_digest
            || selection != &version["selection"]
            || self.plan["selection_sha256"] != version["selection_sha256"]
            || selection["target"]
                != json!({"bucket":attempt.bucket,"owner":attempt.bucket_owner,"region":attempt.region})
            || selection["deployment_digest"] != attempt.deployment_digest
            || !selection["target_keys"].as_array().is_some_and(|keys| {
                keys.iter()
                    .any(|k| k.as_str() == Some(attempt.storage_key.as_str()))
            })
            || self.plan["cleanup_role"] != role
            || self.plan["cleanup_identity"] != json!({"role_id":role_id,"trust_policy":trust})
        {
            return Err(denied());
        }
        let expected = merge(
            &self.plan["previous_policy"],
            required(selection, role, role_id)?,
        )?;
        if self.plan["desired_policy"] != expected {
            return Err(denied());
        }
        Ok(())
    }

    pub(super) fn verify_readback(&self, raw: &[u8]) -> Result<(), ArtifactDataError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Response {
            policy: String,
        }
        let response: Response = serde_json::from_slice(raw).map_err(|_| uncertain())?;
        if response.policy.len() > MAX_BUCKET_POLICY {
            return Err(uncertain());
        }
        let policy = strict_json(&response.policy)?;
        if policy != self.plan["desired_policy"] {
            return Err(uncertain());
        }
        Ok(())
    }
}

// Reject duplicate fields throughout nested provider JSON.
fn strict_json(raw: &str) -> Result<Value, ArtifactDataError> {
    use serde::de::{self, MapAccess, SeqAccess, Visitor};
    use std::fmt;
    struct Strict(Value);
    impl<'de> Deserialize<'de> for Strict {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> Visitor<'de> for V {
                type Value = Strict;
                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("unambiguous JSON")
                }
                fn visit_bool<E: de::Error>(self, v: bool) -> Result<Strict, E> {
                    Ok(Strict(json!(v)))
                }
                fn visit_i64<E: de::Error>(self, v: i64) -> Result<Strict, E> {
                    Ok(Strict(json!(v)))
                }
                fn visit_u64<E: de::Error>(self, v: u64) -> Result<Strict, E> {
                    Ok(Strict(json!(v)))
                }
                fn visit_str<E: de::Error>(self, v: &str) -> Result<Strict, E> {
                    Ok(Strict(json!(v)))
                }
                fn visit_unit<E: de::Error>(self) -> Result<Strict, E> {
                    Ok(Strict(Value::Null))
                }
                fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Strict, A::Error> {
                    let mut values = Vec::new();
                    while let Some(Strict(v)) = a.next_element()? {
                        values.push(v);
                    }
                    Ok(Strict(Value::Array(values)))
                }
                fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Strict, A::Error> {
                    let mut values = serde_json::Map::new();
                    while let Some((k, Strict(v))) = a.next_entry::<String, Strict>()? {
                        if values.insert(k, v).is_some() {
                            return Err(de::Error::custom("duplicate JSON key"));
                        }
                    }
                    Ok(Strict(Value::Object(values)))
                }
            }
            d.deserialize_any(V)
        }
    }
    let Strict(value) = serde_json::from_str(raw).map_err(|_| uncertain())?;
    if !portable(&value) {
        return Err(uncertain());
    }
    Ok(value)
}

#[cfg(test)]
pub(super) fn fixture_plan() -> Value {
    let selection = json!({
        "tenant_id":"00000000-0000-4000-8000-000000000001",
        "data_owner_id":"00000000-0000-4000-8000-000000000002",
        "namespace_instance_id":"00000000-0000-4000-8000-000000000003",
        "target":{"bucket":"fixture-bucket","owner":"123456789012","region":"eu-west-1"},
        "target_keys":["fixture/key"],"deployment_digest":format!("sha256:{}","c".repeat(64))
    });
    let role = "arn:aws:iam::123456789012:role/cleanup";
    let id = "AROAABCDEFGHIJKLMNOP";
    let trust = json!({"Version":"2012-10-17","Statement":[{
        "Effect":"Allow","Action":"sts:AssumeRole","Principal":{"AWS":"arn:aws:iam::123456789012:role/issuer"},
        "Condition":{"StringLike":{"aws:userid":"AROAQRSTUVWXYZABCDEF:*"}}
    }]});
    let desired = merge(&Value::Null, required(&selection, role, id).unwrap()).unwrap();
    json!({"schema":"rustok-aws-s3-restore-fence-v1","selection":selection,
        "selection_sha256":"a".repeat(64),"cleanup_role":role,
        "cleanup_identity":{"role_id":id,"trust_policy":trust},
        "previous_policy":null,"desired_policy":desired})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_policy_requires_exact_readback_and_unique_fields() {
        let fence = ReviewedFence::new(fixture_plan()).unwrap();
        let raw =
            serde_json::to_vec(&json!({"Policy":canonical_json(&fence.plan["desired_policy"])}))
                .unwrap();
        assert!(fence.verify_readback(&raw).is_ok());
        let mut drift = fence.plan["desired_policy"].clone();
        assert!(drift["Statement"].as_array_mut().unwrap().pop().is_some());
        let raw = serde_json::to_vec(&json!({"Policy":canonical_json(&drift)})).unwrap();
        assert!(fence.verify_readback(&raw).is_err());
        assert!(strict_json(r#"{"Statement":[{"Effect":"Allow","Effect":"Deny"}]}"#).is_err());
    }

    #[test]
    fn additive_policy_preserves_predecessor_and_rejects_sid_collision() {
        let plan = fixture_plan();
        let required = required(
            &plan["selection"],
            plan["cleanup_role"].as_str().unwrap(),
            plan["cleanup_identity"]["role_id"].as_str().unwrap(),
        )
        .unwrap();
        let mut previous =
            json!({"Version":"2012-10-17","Statement":[{"Sid":"Other","Effect":"Deny"}]});
        let merged = merge(&previous, required.clone()).unwrap();
        assert_eq!(merged["Statement"][0], previous["Statement"][0]);
        previous["Statement"][0]["Sid"] = required[0]["Sid"].clone();
        assert!(merge(&previous, required).is_err());
    }
}
