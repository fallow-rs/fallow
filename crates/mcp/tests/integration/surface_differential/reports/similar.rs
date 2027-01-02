//! Exercise the real discovery and inspect paths without a model download.
//! The companion returns a fixed unit vector for the fixture's one distinct
//! function body. Only pairs that touch the selected file belong in the report.

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use ed25519_dalek::{Signer, SigningKey};
use ml_dsa::MlDsa65;
use serde_json::{Value, json};

use super::{cli_with_binary, env, fixture, mcp_with_binary, normalize, surfaces};

const TEST_PROVIDER_SEED: [u8; 32] = [0xAA; 32];

fn sign_test_provider(path: &Path) {
    let bytes = fs::read(path).unwrap();
    let ed_sig = SigningKey::from_bytes(&TEST_PROVIDER_SEED)
        .sign(&bytes)
        .to_bytes();
    let mldsa_sig = ml_dsa::SigningKey::<MlDsa65>::from_seed(&TEST_PROVIDER_SEED.into())
        .expanded_key()
        .sign_deterministic(&bytes, &[])
        .unwrap()
        .encode()
        .to_vec();

    let mut sig_name = OsString::from(path.as_os_str());
    sig_name.push(".sig");
    fs::write(PathBuf::from(sig_name), ed_sig).unwrap();

    let mut mldsa_name = OsString::from(path.as_os_str());
    mldsa_name.push(".mldsa65.sig");
    fs::write(PathBuf::from(mldsa_name), mldsa_sig).unwrap();
}

fn provider(dir: &Path) {
    let contract: Value = serde_json::from_str(include_str!(
        "../../../../../similar/similar-code-protocol.json"
    ))
    .unwrap();
    let model = &contract["model"];
    let bytes: u64 = model["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["size"].as_u64().unwrap())
        .sum();
    let status = json!({
        "protocol_version":contract["wire_protocol_version"],
        "embedding_semantics_version":contract["embedding_semantics_version"],
        "sidecar_version":env!("CARGO_PKG_VERSION"),"model_ready":true,
        "model_id":model["id"],"model_revision":model["revision"],
        "dimensions":model["dimensions"],"max_tokens":model["max_tokens"],
        "license":model["license"],"cache_dir":dir.join("cache"),
        "download_bytes":bytes,"analysis_offline":true,"integrity_verified":true
    });
    let mut vector = vec![0; usize::try_from(model["dimensions"].as_u64().unwrap()).unwrap()];
    vector[0] = 1;
    let response = json!({
        "protocol_version":status["protocol_version"],
        "embedding_semantics_version":status["embedding_semantics_version"],
        "model_revision":model["revision"],"dimensions":model["dimensions"],
        "vectors":[{"key":0,"values":vector}],"timing":{"inference_ms":0},
        "status":"complete","completion":{
            "requested_functions":1,"embedded_functions":1,"skipped_functions":0,"truncated_functions":0,
            "applied_limits":{"max_functions":1,"max_total_source_bytes":4096,
                "max_source_bytes_per_function":4096,"max_tokens":model["max_tokens"],"batch_size":1,"timeout_ms":1000}
        }
    });
    fs::write(dir.join("status.json"), format!("{status}\n")).unwrap();
    fs::write(dir.join("response.json"), format!("{response}\n")).unwrap();
    let script = dir.join("fallow-similar-code");
    fs::write(
        &script,
        r#"#!/bin/sh
case "$1" in
  status) cat status.json ;;
  serve) read -r request && cat response.json ;;
  *) exit 2 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    sign_test_provider(&script);
}

#[test]
fn similar_code() {
    let run = fixture();
    let root = &run.root;
    fs::copy(root.join("src/a.ts"), root.join("src/c.ts")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("fallow");
    let cli = crate::fallow_binary();
    if fs::hard_link(&cli, &binary).is_err() {
        fs::copy(&cli, &binary).unwrap();
    }
    provider(dir.path());
    let reference = cli_with_binary(
        root,
        &["similar-code", "--no-cache", "--file", "src/a.ts"],
        &binary,
    );
    let response = mcp_with_binary(
        root,
        "similar_code",
        json!({"kind":"find","no_cache":true,"files":["src/a.ts"]}),
        &binary,
    );
    assert_eq!(reference, normalize::report(response));
    if let Some(addon) = surfaces::node_addon() {
        let options = json!({"root":root,"noCache":true,"files":["src/a.ts"],"adapterProviderPath":dir.path().join("fallow-similar-code")});
        let result = surfaces::node(&addon, "similarCode", &options, root, env());
        normalize::equal_js("similarCode", &reference, &normalize::report(result));

        // Negative check: an unsigned adapterProviderPath must be rejected by Rust.
        let unsigned_dir = tempfile::tempdir().unwrap();
        let unsigned_script = unsigned_dir.path().join("fallow-similar-code");
        fs::copy(dir.path().join("fallow-similar-code"), &unsigned_script).unwrap();
        fs::set_permissions(&unsigned_script, fs::Permissions::from_mode(0o700)).unwrap();
        let unsigned_options = json!({"root":root,"noCache":true,"files":["src/a.ts"],"adapterProviderPath":unsigned_script});
        let output = surfaces::command(Path::new("node"), env())
            .current_dir(root)
            .arg("-e")
            .arg(
                "const binding = require(process.argv[1]);\
                 const options = JSON.parse(process.argv[2]);\
                 binding.similarCode(options).then(\
                   () => process.exit(0),\
                   (err) => { process.stderr.write(String(err)); process.exit(2); }\
                 );",
            )
            .arg(addon.join("index.js"))
            .arg(unsigned_options.to_string())
            .output()
            .expect("run node negative signature check");
        assert_eq!(
            output.status.code(),
            Some(2),
            "unsigned adapterProviderPath must be rejected; stdout={}, stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("missing signature") || stderr.contains("was rejected"),
            "unexpected error for unsigned adapterProviderPath: {stderr}"
        );
    }
    assert_eq!(reference["candidates"].as_array().unwrap().len(), 2);
    let candidate = &reference["candidates"][0];
    let id = candidate["candidate_id"]
        .as_str()
        .expect("one similar pair");
    let snapshot = json!({"schema_version":reference["schema_version"],"generation":reference["generation"],
        "candidate":candidate,"completion":reference["completion"],"diagnostics":reference["diagnostics"]});
    let path = dir.path().join("candidates.json");
    fs::write(&path, reference.to_string()).unwrap();
    super::compare(
        &run,
        &[
            "similar-code",
            "inspect",
            id,
            "--candidates",
            path.to_str().unwrap(),
        ],
        "similar_code",
        json!({"kind":"inspect","candidate_id":id,"snapshot":snapshot}),
    );
}
