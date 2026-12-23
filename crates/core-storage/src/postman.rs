//! Postman Collection v2.1 and Postman Environment JSON importer.

use std::path::PathBuf;

use core_model::{
    ApiKeyLocation, AuthConfig, Collection, CollectionFolder, CollectionItem, EnvVariable,
    Environment, HttpMethod, KeyValueRow, MultipartField, MultipartFieldValue, RequestBody,
    RequestSpec,
};
use serde::Deserialize;
use serde_json::Value;

use crate::error::StorageError;
use crate::workspace::WorkspaceStore;

/// Parses a Postman Collection v2.1 JSON document into a [`Collection`].
pub fn parse_postman_collection(json: &str) -> Result<Collection, StorageError> {
    let doc: PostmanCollection = serde_json::from_str(json)?;
    if doc.info.name.trim().is_empty() {
        return Err(StorageError::InvalidPostman(
            "collection info.name is empty".into(),
        ));
    }

    let mut collection = Collection::new(doc.info.name);
    collection.description = doc.info.description.unwrap_or_default();
    collection.items = doc
        .item
        .into_iter()
        .map(convert_item)
        .collect::<Result<Vec<_>, _>>()?;

    Ok(collection)
}

/// Parses a Postman Environment JSON document into an [`Environment`].
pub fn parse_postman_environment(json: &str) -> Result<Environment, StorageError> {
    let doc: PostmanEnvironment = serde_json::from_str(json)?;
    if doc.name.trim().is_empty() {
        return Err(StorageError::InvalidPostman(
            "environment name is empty".into(),
        ));
    }

    let mut env = Environment::new(doc.name);
    env.variables = doc
        .values
        .into_iter()
        .map(|v| {
            let mut var = if v.var_type.as_deref() == Some("secret") {
                EnvVariable::secret(v.key, v.value.unwrap_or_default())
            } else {
                EnvVariable::new(v.key, v.value.unwrap_or_default())
            };
            var.enabled = v.enabled.unwrap_or(true);
            var
        })
        .collect();

    Ok(env)
}

/// Parses a Postman Collection v2.1 JSON string and saves it as YAML inside `workspace`.
pub fn import_postman_collection(
    workspace: &WorkspaceStore,
    json: &str,
) -> Result<(Collection, PathBuf), StorageError> {
    let collection = parse_postman_collection(json)?;
    let path = workspace.save_collection(&collection)?;
    Ok((collection, path))
}

/// Parses a Postman Environment JSON string and saves it as YAML inside `workspace`.
pub fn import_postman_environment(
    workspace: &WorkspaceStore,
    json: &str,
) -> Result<(Environment, PathBuf), StorageError> {
    let env = parse_postman_environment(json)?;
    let path = workspace.save_environment(&env)?;
    Ok((env, path))
}

fn convert_item(item: PostmanItem) -> Result<CollectionItem, StorageError> {
    if let Some(children) = item.item {
        let mut folder = CollectionFolder::new(item.name);
        folder.description = item.description.unwrap_or_default();
        folder.items = children
            .into_iter()
            .map(convert_item)
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(CollectionItem::Folder(folder));
    }

    let req = item.request.ok_or_else(|| {
        StorageError::InvalidPostman(format!(
            "item '{}' has neither 'item' nor 'request'",
            item.name
        ))
    })?;

    let method = req
        .method
        .as_deref()
        .unwrap_or("GET")
        .parse::<HttpMethod>()
        .unwrap_or(HttpMethod::Get);

    let (url, params) = match req.url {
        Some(PostmanUrl::Raw(raw)) => (raw, Vec::new()),
        Some(PostmanUrl::Object(obj)) => {
            let query_rows = obj
                .query
                .unwrap_or_default()
                .into_iter()
                .map(|kv| {
                    KeyValueRow::with_description(
                        kv.key.unwrap_or_default(),
                        kv.value.unwrap_or_default(),
                        kv.description.unwrap_or_default(),
                        !kv.disabled.unwrap_or(false),
                    )
                })
                .collect();
            (obj.raw.unwrap_or_default(), query_rows)
        }
        None => (String::new(), Vec::new()),
    };

    let mut spec = RequestSpec::new(method, url);
    spec.name = item.name;
    spec.params = params;
    spec.headers = req
        .header
        .unwrap_or_default()
        .into_iter()
        .map(|h| {
            KeyValueRow::with_description(
                h.key.unwrap_or_default(),
                h.value.unwrap_or_default(),
                h.description.unwrap_or_default(),
                !h.disabled.unwrap_or(false),
            )
        })
        .collect();
    spec.auth = convert_auth(req.auth);
    spec.body = convert_body(req.body);

    if let Some(events) = item.event {
        for event in events {
            let code = event
                .script
                .and_then(|s| s.exec)
                .map(|lines| lines.join("\n"))
                .unwrap_or_default();
            match event.listen.as_deref() {
                Some("prerequest") => spec.pre_request_script = code,
                Some("test") => spec.post_response_script = code,
                _ => {}
            }
        }
    }

    Ok(CollectionItem::Request(Box::new(spec)))
}

fn convert_auth(auth: Option<PostmanAuth>) -> AuthConfig {
    let Some(auth) = auth else {
        return AuthConfig::None;
    };

    match auth.auth_type.as_deref() {
        Some("bearer") => {
            let token = find_auth_kv(&auth.bearer, "token").unwrap_or_default();
            AuthConfig::Bearer { token }
        }
        Some("basic") => AuthConfig::Basic {
            username: find_auth_kv(&auth.basic, "username").unwrap_or_default(),
            password: find_auth_kv(&auth.basic, "password").unwrap_or_default(),
        },
        Some("apikey") => {
            let key = find_auth_kv(&auth.apikey, "key").unwrap_or_default();
            let value = find_auth_kv(&auth.apikey, "value").unwrap_or_default();
            let add_to = match find_auth_kv(&auth.apikey, "in").as_deref() {
                Some("query") => ApiKeyLocation::Query,
                _ => ApiKeyLocation::Header,
            };
            AuthConfig::ApiKey { key, value, add_to }
        }
        _ => AuthConfig::None,
    }
}

fn find_auth_kv(entries: &Option<Vec<PostmanAuthKv>>, target_key: &str) -> Option<String> {
    entries.as_ref()?.iter().find_map(|entry| {
        if entry.key == target_key {
            entry.value.as_ref().map(value_to_string)
        } else {
            None
        }
    })
}

fn value_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn convert_body(body: Option<PostmanBody>) -> RequestBody {
    let Some(body) = body else {
        return RequestBody::None;
    };

    match body.mode.as_deref() {
        Some("raw") => {
            let raw = body.raw.unwrap_or_default();
            let lang = body
                .options
                .and_then(|o| o.raw)
                .and_then(|r| r.language)
                .unwrap_or_default()
                .to_ascii_lowercase();
            if lang == "json" {
                RequestBody::Json(raw)
            } else {
                let content_type = match lang.as_str() {
                    "xml" => "application/xml",
                    "html" => "text/html",
                    "javascript" => "application/javascript",
                    _ => "text/plain",
                }
                .to_owned();
                RequestBody::Raw {
                    content: raw,
                    content_type,
                }
            }
        }
        Some("urlencoded") => {
            let rows = body
                .urlencoded
                .unwrap_or_default()
                .into_iter()
                .map(|kv| {
                    KeyValueRow::with_description(
                        kv.key.unwrap_or_default(),
                        kv.value.unwrap_or_default(),
                        kv.description.unwrap_or_default(),
                        !kv.disabled.unwrap_or(false),
                    )
                })
                .collect();
            RequestBody::FormUrlEncoded(rows)
        }
        Some("formdata") => {
            let fields = body
                .formdata
                .unwrap_or_default()
                .into_iter()
                .map(|f| {
                    let key = f.key.unwrap_or_default();
                    let enabled = !f.disabled.unwrap_or(false);
                    let description = f.description.unwrap_or_default();
                    let value = if f.field_type.as_deref() == Some("file") {
                        let path_str = f.src.as_ref().map(value_to_string).unwrap_or_default();
                        MultipartFieldValue::File {
                            path: PathBuf::from(path_str),
                            file_name: None,
                            content_type: f.content_type,
                        }
                    } else {
                        MultipartFieldValue::Text(f.value.unwrap_or_default())
                    };
                    let mut field = MultipartField::text(key, "");
                    field.enabled = enabled;
                    field.description = description;
                    field.value = value;
                    field
                })
                .collect();
            RequestBody::Multipart(fields)
        }
        _ => RequestBody::None,
    }
}

// ---------------------------------------------------------------------------
// Postman JSON schema structs
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct PostmanCollection {
    info: PostmanInfo,
    #[serde(default)]
    item: Vec<PostmanItem>,
}

#[derive(Debug, Deserialize)]
struct PostmanInfo {
    name: String,
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PostmanItem {
    name: String,
    description: Option<String>,
    item: Option<Vec<PostmanItem>>,
    request: Option<PostmanRequest>,
    event: Option<Vec<PostmanEvent>>,
}

#[derive(Debug, Deserialize)]
struct PostmanRequest {
    method: Option<String>,
    header: Option<Vec<PostmanKv>>,
    body: Option<PostmanBody>,
    url: Option<PostmanUrl>,
    auth: Option<PostmanAuth>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum PostmanUrl {
    Raw(String),
    Object(PostmanUrlObject),
}

#[derive(Debug, Deserialize)]
struct PostmanUrlObject {
    raw: Option<String>,
    query: Option<Vec<PostmanKv>>,
}

#[derive(Debug, Deserialize)]
struct PostmanKv {
    key: Option<String>,
    value: Option<String>,
    description: Option<String>,
    disabled: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct PostmanBody {
    mode: Option<String>,
    raw: Option<String>,
    urlencoded: Option<Vec<PostmanKv>>,
    formdata: Option<Vec<PostmanFormDataField>>,
    options: Option<PostmanBodyOptions>,
}

#[derive(Debug, Deserialize)]
struct PostmanBodyOptions {
    raw: Option<PostmanRawOptions>,
}

#[derive(Debug, Deserialize)]
struct PostmanRawOptions {
    language: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PostmanFormDataField {
    key: Option<String>,
    value: Option<String>,
    #[serde(rename = "type")]
    field_type: Option<String>,
    src: Option<Value>,
    description: Option<String>,
    disabled: Option<bool>,
    #[serde(rename = "contentType")]
    content_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PostmanAuth {
    #[serde(rename = "type")]
    auth_type: Option<String>,
    bearer: Option<Vec<PostmanAuthKv>>,
    basic: Option<Vec<PostmanAuthKv>>,
    apikey: Option<Vec<PostmanAuthKv>>,
}

#[derive(Debug, Deserialize)]
struct PostmanAuthKv {
    key: String,
    value: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct PostmanEvent {
    listen: Option<String>,
    script: Option<PostmanScript>,
}

#[derive(Debug, Deserialize)]
struct PostmanScript {
    exec: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct PostmanEnvironment {
    name: String,
    #[serde(default)]
    values: Vec<PostmanEnvValue>,
}

#[derive(Debug, Deserialize)]
struct PostmanEnvValue {
    key: String,
    value: Option<String>,
    enabled: Option<bool>,
    #[serde(rename = "type")]
    var_type: Option<String>,
}
