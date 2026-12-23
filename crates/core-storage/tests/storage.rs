use std::collections::HashMap;

use core_model::{
    ApiKeyLocation, AuthConfig, Collection, CollectionFolder, CollectionItem, EnvVariable,
    Environment, HttpMethod, KeyValueRow, MultipartField, RequestBody, RequestSpec,
};
use core_storage::{
    DEFAULT_HISTORY_CAP, SqliteStore, StoredCookie, VariableContext, WorkspaceStore,
    import_postman_collection, import_postman_environment, resolve_string, resolve_variables,
    sanitize_name,
};
use tempfile::TempDir;

#[test]
fn yaml_environment_and_collection_crud_roundtrip() {
    let temp = TempDir::new().expect("tempdir");
    let store = WorkspaceStore::open(temp.path()).expect("open workspace");

    // Environment CRUD with secret flag.
    let mut env = Environment::new("Staging");
    env.variables
        .push(EnvVariable::new("base_url", "https://staging.example.com"));
    env.variables
        .push(EnvVariable::secret("api_token", "super-secret-value"));
    let env_path = store.save_environment(&env).expect("save env");
    assert!(env_path.exists());
    let yaml_text = std::fs::read_to_string(&env_path).expect("read env yaml");
    assert!(yaml_text.contains("is_secret: true"));

    let loaded_env = store.load_environment("Staging").expect("load env");
    assert_eq!(loaded_env, env);
    assert_eq!(store.list_environments().expect("list envs").len(), 1);

    // Nested Collection CRUD.
    let mut req_root = RequestSpec::new(HttpMethod::Get, "{{base_url}}/health");
    req_root.name = "Health Check".into();

    let mut req_nested = RequestSpec::new(HttpMethod::Post, "{{base_url}}/users");
    req_nested.name = "Create User".into();
    req_nested.body = RequestBody::Json(r#"{"name":"Alice"}"#.into());
    req_nested.auth = AuthConfig::Bearer {
        token: "{{api_token}}".into(),
    };

    let mut sub_folder = CollectionFolder::new("Users");
    sub_folder
        .items
        .push(CollectionItem::Request(Box::new(req_nested.clone())));

    let mut auth_folder = CollectionFolder::new("Admin");
    auth_folder.items.push(CollectionItem::Folder(sub_folder));

    let mut collection = Collection::new("My API");
    collection.description = "Primary workspace collection".into();
    collection.items.push(CollectionItem::Folder(auth_folder));
    collection
        .items
        .push(CollectionItem::Request(Box::new(req_root.clone())));

    let col_dir = store.save_collection(&collection).expect("save collection");
    assert!(col_dir.join("collection.yaml").exists());
    assert!(col_dir.join("health-check.yaml").exists());
    assert!(
        col_dir
            .join("admin")
            .join("users")
            .join("create-user.yaml")
            .exists()
    );

    let loaded_col = store.load_collection("My API").expect("load collection");
    assert_eq!(loaded_col, collection);
    assert_eq!(store.list_collections().expect("list collections").len(), 1);

    // Single request save, update, and delete inside nested folder.
    let mut extra = RequestSpec::new(HttpMethod::Delete, "{{base_url}}/users/1");
    extra.name = "Delete User".into();
    let extra_path = store
        .save_request("My API", &["Admin", "Users"], &extra)
        .expect("save request");
    assert!(extra_path.exists());

    extra.url = "{{base_url}}/users/2".into();
    let updated_path = store
        .save_request("My API", &["Admin", "Users"], &extra)
        .expect("update request");
    assert_eq!(updated_path, extra_path);

    store
        .delete_request("My API", &["Admin", "Users"], extra.id)
        .expect("delete request");
    assert!(!extra_path.exists());

    // Delete collection and environment.
    store
        .delete_collection("My API")
        .expect("delete collection");
    assert!(
        store
            .list_collections()
            .expect("list collections")
            .is_empty()
    );

    store.delete_environment("Staging").expect("delete env");
    assert!(store.list_environments().expect("list envs").is_empty());
}

#[test]
fn rename_environment_and_collection_remove_old_slugs() {
    let temp = TempDir::new().expect("tempdir");
    let store = WorkspaceStore::open(temp.path()).expect("open workspace");

    let mut env = Environment::new("aaa");
    env.variables
        .push(EnvVariable::new("base_url", "https://aaa.example.com"));
    let old_env_path = store.save_environment(&env).expect("save env");
    assert!(old_env_path.exists());

    env.name = "Staging Env".into();
    let new_env_path = store
        .rename_environment("aaa", &env)
        .expect("rename environment");
    assert!(new_env_path.exists());
    assert!(
        !old_env_path.exists(),
        "old environment file should be removed"
    );
    let envs = store.list_environments().expect("list envs");
    assert_eq!(envs.len(), 1);
    assert_eq!(envs[0].name, "Staging Env");

    let mut col = Collection::new("Old Service");
    let req = RequestSpec::new(HttpMethod::Get, "{{base_url}}/ping");
    col.items.push(CollectionItem::Request(Box::new(req)));
    let old_col_dir = store.save_collection(&col).expect("save col");
    assert!(old_col_dir.exists());

    col.name = "New Service".into();
    let new_col_dir = store
        .rename_collection("Old Service", &col)
        .expect("rename collection");
    assert!(new_col_dir.exists());
    assert!(
        !old_col_dir.exists(),
        "old collection directory should be removed"
    );
    let cols = store.list_collections().expect("list cols");
    assert_eq!(cols.len(), 1);
    assert_eq!(cols[0].name, "New Service");
}

#[test]
fn sanitize_name_handles_windows_reserved_and_special_chars() {
    assert_eq!(
        sanitize_name("My API: v2/beta*").expect("ok"),
        "my-api-v2-beta"
    );
    assert_eq!(sanitize_name("CON").expect("ok"), "con_");
    assert!(sanitize_name("   ").is_err());
    assert!(sanitize_name("...").is_err());
}

#[test]
fn variable_precedence_dynamic_and_unresolved_reporting() {
    let mut global = Environment::new("Global");
    global
        .variables
        .push(EnvVariable::new("base_url", "https://global.example.com"));
    global.variables.push(EnvVariable::new("env_tag", "global"));
    let mut disabled = EnvVariable::new("disabled_var", "should-not-apply");
    disabled.enabled = false;
    global.variables.push(disabled);

    let mut active = Environment::new("Local");
    active
        .variables
        .push(EnvVariable::new("base_url", "https://local.example.com"));
    active
        .variables
        .push(EnvVariable::new("token", "active-tok"));

    let mut runtime = HashMap::new();
    runtime.insert(
        "base_url".to_owned(),
        "https://runtime.example.com".to_owned(),
    );

    let ctx = VariableContext {
        global_env: Some(&global),
        active_env: Some(&active),
        runtime_vars: Some(&runtime),
    };

    let mut spec = RequestSpec::new(HttpMethod::Post, "{{base_url}}/items/{{missing_id}}");
    spec.params.push(KeyValueRow::new("tag", "{{env_tag}}"));
    spec.params.push(KeyValueRow::with_description(
        "unused",
        "{{ignored_disabled}}",
        "",
        false,
    ));
    spec.headers
        .push(KeyValueRow::new("X-Missing", "{{missing_id}}"));
    spec.headers
        .push(KeyValueRow::new("X-Disabled-Check", "{{disabled_var}}"));
    spec.auth = AuthConfig::Bearer {
        token: "{{token}}".into(),
    };
    spec.body =
        RequestBody::Json(r#"{"ts":"{{$timestamp}}","id":"{{$guid}}","n":{{$randomInt}}}"#.into());

    let res = resolve_variables(&spec, &ctx);
    assert_eq!(
        res.spec.url,
        "https://runtime.example.com/items/{{missing_id}}"
    );
    assert_eq!(res.spec.params[0].value, "global");
    assert_eq!(res.spec.params[1].value, "{{ignored_disabled}}");
    assert_eq!(
        res.spec.auth,
        AuthConfig::Bearer {
            token: "active-tok".into()
        }
    );
    assert_eq!(res.unresolved, vec!["missing_id", "disabled_var"]);

    let RequestBody::Json(body) = res.spec.body else {
        panic!("expected json body");
    };
    let parsed: serde_json::Value = serde_json::from_str(&body).expect("valid json body");
    let ts: i64 = parsed["ts"]
        .as_str()
        .expect("ts string")
        .parse()
        .expect("i64");
    assert!(ts > 1_700_000_000);
    let guid = parsed["id"].as_str().expect("guid string");
    assert_eq!(guid.len(), 36);
    let n = parsed["n"].as_u64().expect("randomInt u64");
    assert!(n < 1000);

    // Multipart text field interpolation.
    let mut mp_spec = RequestSpec::new(HttpMethod::Post, "https://example.com");
    mp_spec.body = RequestBody::Multipart(vec![MultipartField::text("env", "{{ env_tag }}")]);
    let mp_res = resolve_variables(&mp_spec, &ctx);
    assert!(mp_res.unresolved.is_empty());
    let RequestBody::Multipart(fields) = mp_res.spec.body else {
        panic!("expected multipart");
    };
    assert_eq!(
        fields[0].value,
        core_model::MultipartFieldValue::Text("global".into())
    );

    let (single, single_unresolved) = resolve_string("hello {{token}} {{nope}}", &ctx);
    assert_eq!(single, "hello active-tok {{nope}}");
    assert_eq!(single_unresolved, vec!["nope"]);
}

#[test]
fn sqlite_wal_history_cap_and_cookie_jar() {
    assert_eq!(DEFAULT_HISTORY_CAP, 500);
    let temp = TempDir::new().expect("tempdir");
    let db_path = temp.path().join("rustman.db");
    let mut db = SqliteStore::open(&db_path).expect("open sqlite");

    assert_eq!(
        db.journal_mode().expect("journal mode").to_lowercase(),
        "wal"
    );

    db.set_history_cap(5);
    for i in 0..8 {
        let mut spec = RequestSpec::new(HttpMethod::Get, format!("https://example.com/{i}"));
        spec.name = format!("Req {i}");
        db.record_history(spec.method, &spec.url, 200, 10 + i, 128, &spec)
            .expect("record history");
    }

    let entries = db.list_history(50).expect("list history");
    assert_eq!(entries.len(), 5);
    assert_eq!(entries[0].url, "https://example.com/7");
    assert_eq!(entries[4].url, "https://example.com/3");
    assert_eq!(entries[0].request_spec.name, "Req 7");

    assert!(
        db.delete_history_entry(entries[0].id)
            .expect("delete entry")
    );
    assert_eq!(db.list_history(50).expect("list").len(), 4);
    db.clear_history().expect("clear history");
    assert!(db.list_history(50).expect("list").is_empty());

    // Cookie Jar CRUD.
    let mut c1 = StoredCookie::new("API.Example.COM", "session", "abc");
    c1.http_only = true;
    c1.secure = true;
    db.set_cookie(&c1).expect("set cookie");

    // Upsert same (domain, path, name).
    c1.value = "xyz".into();
    db.set_cookie(&c1).expect("update cookie");

    let c2 = StoredCookie::new("other.example.com", "theme", "dark");
    db.set_cookie(&c2).expect("set other cookie");

    let api_cookies = db
        .get_cookies_for_domain("api.example.com")
        .expect("get cookies");
    assert_eq!(api_cookies.len(), 1);
    assert_eq!(api_cookies[0].value, "xyz");
    assert!(api_cookies[0].http_only);

    assert_eq!(db.list_all_cookies().expect("list all").len(), 2);
    assert_eq!(
        db.clear_cookies_for_domain("api.example.com")
            .expect("clear domain"),
        1
    );
    assert_eq!(db.list_all_cookies().expect("list all").len(), 1);
    db.clear_all_cookies().expect("clear all");
    assert!(db.list_all_cookies().expect("list all").is_empty());
}

#[test]
fn postman_v2_1_collection_and_environment_import() {
    let temp = TempDir::new().expect("tempdir");
    let store = WorkspaceStore::open(temp.path()).expect("open workspace");

    let collection_json = r#"{
      "info": {
        "name": "Rustman Demo",
        "description": "Nested import test",
        "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
      },
      "item": [
        {
          "name": "Users",
          "item": [
            {
              "name": "List Users",
              "request": {
                "method": "GET",
                "header": [
                  { "key": "Accept", "value": "application/json" }
                ],
                "auth": {
                  "type": "apikey",
                  "apikey": [
                    { "key": "key", "value": "x-api-key" },
                    { "key": "value", "value": "{{api_key}}" },
                    { "key": "in", "value": "query" }
                  ]
                },
                "url": {
                  "raw": "{{base_url}}/users?page=1",
                  "query": [
                    { "key": "page", "value": "1" },
                    { "key": "debug", "value": "true", "disabled": true }
                  ]
                }
              },
              "event": [
                {
                  "listen": "prerequest",
                  "script": { "exec": ["console.log('pre');"] }
                },
                {
                  "listen": "test",
                  "script": { "exec": ["pm.test('ok', () => {});"] }
                }
              ]
            },
            {
              "name": "Nested Folder",
              "item": [
                {
                  "name": "Create User",
                  "request": {
                    "method": "POST",
                    "body": {
                      "mode": "raw",
                      "raw": "{\"name\":\"Bob\"}",
                      "options": { "raw": { "language": "json" } }
                    },
                    "url": "{{base_url}}/users"
                  }
                }
              ]
            }
          ]
        }
      ]
    }"#;

    let (col, col_path) =
        import_postman_collection(&store, collection_json).expect("import collection");
    assert!(col_path.join("collection.yaml").exists());
    assert_eq!(col.name, "Rustman Demo");

    let reloaded = store
        .load_collection("Rustman Demo")
        .expect("reload imported collection");
    assert_eq!(reloaded.items.len(), 1);

    let CollectionItem::Folder(users_folder) = &reloaded.items[0] else {
        panic!("expected Users folder");
    };
    assert_eq!(users_folder.name, "Users");
    assert_eq!(users_folder.items.len(), 2);

    let CollectionItem::Folder(nested) = &users_folder.items[0] else {
        panic!("expected Nested Folder (sorted before requests)");
    };
    assert_eq!(nested.name, "Nested Folder");
    let CollectionItem::Request(create_req) = &nested.items[0] else {
        panic!("expected Create User request");
    };
    assert_eq!(create_req.method, HttpMethod::Post);
    assert_eq!(
        create_req.body,
        RequestBody::Json("{\"name\":\"Bob\"}".into())
    );

    let CollectionItem::Request(list_req) = &users_folder.items[1] else {
        panic!("expected List Users request");
    };
    assert_eq!(list_req.method, HttpMethod::Get);
    assert_eq!(list_req.params.len(), 2);
    assert!(list_req.params[0].enabled);
    assert!(!list_req.params[1].enabled);
    assert_eq!(
        list_req.auth,
        AuthConfig::ApiKey {
            key: "x-api-key".into(),
            value: "{{api_key}}".into(),
            add_to: ApiKeyLocation::Query,
        }
    );
    assert_eq!(list_req.pre_request_script, "console.log('pre');");
    assert_eq!(list_req.post_response_script, "pm.test('ok', () => {});");

    let env_json = r#"{
      "name": "Prod",
      "values": [
        { "key": "base_url", "value": "https://api.example.com", "enabled": true, "type": "default" },
        { "key": "api_key", "value": "sk-live-123", "enabled": true, "type": "secret" },
        { "key": "old_flag", "value": "1", "enabled": false, "type": "default" }
      ]
    }"#;

    let (env, env_path) = import_postman_environment(&store, env_json).expect("import env");
    assert!(env_path.exists());
    assert_eq!(env.name, "Prod");
    assert_eq!(env.variables.len(), 3);
    assert!(!env.variables[0].is_secret);
    assert!(env.variables[1].is_secret);
    assert!(!env.variables[2].enabled);
}
