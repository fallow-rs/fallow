//! An unset security level is distinct from an explicit off on dedicated surfaces.
use super::Severity;
use fallow_types::rules::{Rule, RuleSurface};
use serde::{Deserialize, Serialize};

macro_rules! levels {
    ($($rule:ident => $field:ident,)*) => {
        /// Security levels in a project or a file override.
        #[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[serde(rename_all = "kebab-case")]
        pub struct SecurityLevels {
            $(#[doc=concat!("Explicit security level for ",stringify!($rule),".")]
            #[serde(default, skip_serializing_if="Option::is_none")]
            pub $field: Option<Severity>,)*
        }
        impl SecurityLevels {
            /// No configured levels.
            pub const EMPTY: Self = Self { $($field: None,)* };
            /// The configured level, before command defaults.
            pub const fn get(&self, rule: Rule) -> Option<Severity> {
                match rule { $(Rule::$rule => self.$field,)* _ => None }
            }
            /// Set a security level and leave other analyses alone.
            pub fn set(&mut self, rule: Rule, severity: Severity) {
                match rule { $(Rule::$rule => self.$field = Some(severity),)* _ => () }
            }
            pub(super) const fn apply(&mut self, overlay: &Self) {
                $(if overlay.$field.is_some() { self.$field = overlay.$field; })*
            }
        }
    }
}

impl SecurityLevels {
    /// Whether at least one security rule is enabled.
    pub fn enabled(&self) -> bool {
        RuleSurface::Security
            .rules()
            .iter()
            .any(|rule| matches!(self.get(rule), Some(Severity::Warn | Severity::Error)))
    }
}

levels! {
    AngularTrustedHtml => angular_trusted_html,
    CleartextTransport => cleartext_transport,
    ClientServerLeak => client_server_leak,
    CodeInjection => code_injection,
    CommandInjection => command_injection,
    DangerousHtml => dangerous_html,
    DeprecatedCipher => deprecated_cipher,
    DomDocumentWrite => dom_document_write,
    DynamicModuleLoad => dynamic_module_load,
    DynamicRegex => dynamic_regex,
    ElectronUnsafeWebpreferences => electron_unsafe_webpreferences,
    HardcodedSecret => hardcoded_secret,
    HeaderInjection => header_injection,
    InsecureCookie => insecure_cookie,
    InsecureRandomness => insecure_randomness,
    InsecureTempFile => insecure_temp_file,
    JqueryHtml => jquery_html,
    JwtAlgNone => jwt_alg_none,
    JwtVerifyMissingAlgorithms => jwt_verify_missing_algorithms,
    LlmCallInjection => llm_call_injection,
    MassAssignment => mass_assignment,
    MysqlMultipleStatements => mysql_multiple_statements,
    NextjsOpenRedirect => nextjs_open_redirect,
    NosqlInjection => nosql_injection,
    OpenRedirect => open_redirect,
    PathTraversal => path_traversal,
    PermissiveCors => permissive_cors,
    PostmessageWildcardOrigin => postmessage_wildcard_origin,
    PrototypePollution => prototype_pollution,
    ReactRouterOpenRedirect => react_router_open_redirect,
    RedosRegex => redos_regex,
    RemixOpenRedirect => remix_open_redirect,
    ResourceAmplification => resource_amplification,
    RouteSendFile => route_send_file,
    SecretPiiLog => secret_pii_log,
    SecretToNetwork => secret_to_network,
    ServerOnlyImport => server_only_import,
    SqlInjection => sql_injection,
    Ssrf => ssrf,
    Ssti => ssti,
    TemplateEscapeBypass => template_escape_bypass,
    TlsValidationDisabled => tls_validation_disabled,
    UnsafeBufferAlloc => unsafe_buffer_alloc,
    UnsafeDeserialization => unsafe_deserialization,
    WeakCrypto => weak_crypto,
    WebviewInjection => webview_injection,
    WorldWritablePermission => world_writable_permission,
    XpathInjection => xpath_injection,
    Xxe => xxe,
    ZipSlip => zip_slip,
}
