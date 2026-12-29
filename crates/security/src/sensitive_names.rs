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
            || (previous.eq_ignore_ascii_case("CONNECTION") && word.eq_ignore_ascii_case("STRING"))
            || ((word.eq_ignore_ascii_case("URL") || word.eq_ignore_ascii_case("URI"))
                && DATABASES.iter().any(|db| previous.eq_ignore_ascii_case(db)))
        {
            return true;
        }
        previous = word;
    }
    false
}

// Split accessToken and APISecret at the start of the final word.
// A run of capitals such as MONKEY or AUTHOR stays intact.
fn name_words(name: &str) -> impl Iterator<Item = &str> {
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .flat_map(|mut part| {
            std::iter::from_fn(move || {
                let bytes = part.as_bytes();
                if bytes.is_empty() {
                    return None;
                }
                let boundary = (1..bytes.len()).find(|&i| {
                    bytes[i].is_ascii_uppercase()
                        && (bytes[i - 1].is_ascii_lowercase()
                            || bytes.get(i + 1).is_some_and(u8::is_ascii_lowercase))
                });
                let (word, rest) = part.split_at(boundary.unwrap_or(bytes.len()));
                part = rest;
                Some(word)
            })
        })
}

const DATABASES: &[&str] = &["DATABASE", "DB", "MONGODB", "POSTGRES", "REDIS"];

const EXTRA_WORDS: &[&str] = &[
    "PGPASSWORD",
    "PASSWD",
    "KEYS",
    "TOKENS",
    "SECRETS",
    "PASSWORDS",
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
            "DATABASE_URI",
            "MONGODB_URI",
            "POSTGRES_URL",
            "REDIS_URL",
            "PGPASSWORD",
            "API_KEYS",
            "JWTSecret",
            "APISecret",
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
