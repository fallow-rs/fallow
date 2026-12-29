//! Name evidence for security reports. A name cannot establish the value of a variable.

use fallow_types::extract::{SECRET_ENV_TOKENS, is_public_env_var};

/// Check a key or a static environment read for words that suggest sensitive data.
#[must_use]
pub fn is_sensitive_name(name: &str) -> bool {
    let name = name
        .strip_prefix("process.env.")
        .or_else(|| name.strip_prefix("import.meta.env."))
        .unwrap_or(name);
    if is_public_env_var(name) {
        return false;
    }

    let mut previous = "";
    for word in name_words(name) {
        if SECRET_ENV_TOKENS
            .iter()
            .chain(EXTRA_WORDS)
            .any(|token| word.eq_ignore_ascii_case(token))
            || PAIRS.iter().any(|(first, second)| {
                previous.eq_ignore_ascii_case(first) && word.eq_ignore_ascii_case(second)
            })
        {
            return true;
        }
        previous = word;
    }
    false
}

// Split accessToken at the capital T. Keep MONKEY and AUTHOR intact.
fn name_words(name: &str) -> impl Iterator<Item = &str> {
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .flat_map(|part| {
            part.as_bytes()
                .chunk_by(|a, b| !(a.is_ascii_lowercase() && b.is_ascii_uppercase()))
        })
        .filter_map(|word| str::from_utf8(word).ok())
}

const PAIRS: &[(&str, &str)] = &[("DATABASE", "URL"), ("DB", "URL"), ("CONNECTION", "STRING")];

const EXTRA_WORDS: &[&str] = &[
    "PASSWD",
    "PWD",
    "CERT",
    "CERTIFICATE",
    "SIGNING",
    "JWT",
    "STRIPE",
    "APIKEY",
    "CLIENTSECRET",
    "DATABASEURL",
    "CONNECTIONSTRING",
];

#[cfg(test)]
mod tests {
    use super::is_sensitive_name;

    #[test]
    fn sensitive_words_and_compounds_respect_name_boundaries() {
        for name in [
            "process.env.STRIPE_SECRET_KEY",
            "import.meta.env.api_token",
            "AWS_SECRET",
            "password",
            "USER_PASSWD",
            "db.pwd",
            "AUTH",
            "CREDENTIALS",
            "private-cert",
            "SIGNING_KEY",
            "JWT",
            "STRIPE",
            "PROD_DATABASE_URL",
            "USERS_DB_URL",
            "SQL_CONNECTION_STRING",
            "apiKey",
            "process.env.accessToken",
            "databaseUrl",
            "clientSecret",
            "connectionString",
        ] {
            assert!(is_sensitive_name(name), "{name}");
        }
        for name in [
            "PORT",
            "HOST",
            "URL",
            "APP_URL",
            "TZ",
            "NODE_ENV",
            "KEYBOARD",
            "MONKEY",
            "AUTHOR",
            "DATABASE_HOST",
            "CONNECTION_TIMEOUT",
            "PUBLIC_KEY",
            "process.env.NEXT_PUBLIC_TOKEN",
            "import.meta.env.VITE_SECRET",
        ] {
            assert!(!is_sensitive_name(name), "{name}");
        }
    }
}
