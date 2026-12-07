//! Firebase plugin.
//!
//! Detects Firebase projects and marks the default Firebase Messaging service
//! worker file as always used.

use super::Plugin;

const ENABLERS: &[&str] = &["firebase"];

const ALWAYS_USED: &[&str] = &[
    "public/firebase-messaging-sw.js",
    "**/public/firebase-messaging-sw.js",
];

define_plugin! {
    struct FirebasePlugin => "firebase",
    enablers: ENABLERS,
    always_used: ALWAYS_USED,
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn does_not_enable_on_firebase_subpackages() {
        let plugin = FirebasePlugin;
        let deps = vec!["@firebase/messaging".to_string()];

        assert!(!plugin.is_enabled_with_deps(&deps, Path::new("/project")));
    }
}
