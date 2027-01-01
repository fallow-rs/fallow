//! The "Why it matters" text of [`crate::explain`]: what goes wrong for a team
//! that keeps the finding. A rule without an entry here uses its full
//! description.

/// The rationale of a dead-code, health, audit or runtime rule.
const RULE_RATIONALES: &[(&str, &str)] = &[
    (
        "fallow/unused-file",
        "Nothing runs this file, yet developers still read, search, and update it during refactors. Bug fixes made here never affect the running program.",
    ),
    (
        "fallow/unused-export",
        "An export that nothing imports still looks like a public API, which discourages developers from changing or removing it. Any helper code used only by that export stays in the project too.",
    ),
    (
        "fallow/unused-dev-dependency",
        "Every local and CI install downloads this package, and its security advisories and version updates still demand review time even though nothing uses it.",
    ),
    (
        "fallow/unused-optional-dependency",
        "The package manager still tries to fetch this package on every install. Its advisories and updates still require review, and readers assume a target platform depends on it.",
    ),
    (
        "fallow/unused-enum-member",
        "Readers treat every enum member as a possible runtime state, so switch statements, mappings, and tests keep extra branches for a value that never occurs.",
    ),
    (
        "fallow/unused-class-member",
        "Nothing calls this member, yet it remains part of the class's public API. Developers still maintain it during refactors and assume a caller depends on it.",
    ),
    (
        "fallow/unused-namespace-member",
        "Nothing reads this member, yet exporting it makes it look like a public API. Developers keep updating it during refactors and hesitate to remove it.",
    ),
    (
        "fallow/unresolved-import",
        "If the runtime or bundler cannot resolve this path either, the build fails or the module throws on load. fallow also misses the dependency edge, so files behind it can appear unused.",
    ),
    (
        "fallow/boundary-coverage",
        "A file outside every zone bypasses all boundary rules and can import from any layer. New code there can violate the architecture without triggering any check.",
    ),
    (
        "fallow/boundary-call-violation",
        "Code in this zone triggers a side effect the architecture forbids here, such as a shell command in domain logic. Tests end up needing that effect, and reviewers do not expect it.",
    ),
    (
        "fallow/stale-suppression",
        "The comment signals a problem where none exists. If a real finding of the same kind appears on that line later, the leftover comment silently hides it.",
    ),
    (
        "fallow/missing-suppression-reason",
        "Without a reason, reviewers cannot tell whether the suppression was a deliberate decision or a shortcut. Later, nobody can verify if it still applies, so it stays indefinitely.",
    ),
    (
        "fallow/unused-catalog-entry",
        "No workspace package uses this pinned version, yet the entry still triggers updates and reviews and makes readers think a workspace depends on it.",
    ),
    (
        "fallow/invalid-client-export",
        "Next.js rejects this export when compiling the route, breaking the page build. Reporting it statically catches the error before anyone runs a build.",
    ),
    (
        "fallow/absent-component-prop",
        "No caller passes this prop, so the component always falls back to its default value. The alternate branch goes unexercised in app code, and the component looks more configurable than it is.",
    ),
    (
        "fallow/absent-component-slot",
        "No caller uses this extension point, so the component always renders its fallback content or nothing. The slot makes the component look more configurable than it is.",
    ),
    (
        "fallow/absent-component-listener",
        "The component announces something that no caller handles. Either a handler is missing and the user action has no effect, or the event is dead code.",
    ),
    (
        "fallow/unused-component-prop",
        "Callers pass a value the component ignores, misleading them into thinking it affects behavior. The unused prop also clutters the component's type signature and call sites.",
    ),
    (
        "fallow/unused-component-emit",
        "Parent components can listen for an event this component never fires. Their handlers never run, and nothing throws an error to warn them.",
    ),
    (
        "fallow/unused-component-output",
        "Parent components can bind to an output this component never emits. Their handlers never run, and nothing throws an error to warn them.",
    ),
    (
        "fallow/unused-svelte-event",
        "The component dispatches an event that no parent handles, so the event has no effect while misleading readers into thinking a parent reacts to it.",
    ),
    (
        "fallow/unused-tagged-error",
        "Type signatures and `catchTag` handlers expect a failure that nothing ever produces. Those handlers are dead code and mislead readers into thinking the error can occur.",
    ),
    (
        "fallow/long-file",
        "Long files are slow to navigate and review. Because more features touch the same file, merge conflicts happen more often.",
    ),
    (
        "fallow/css-token-drift",
        "Hardcoded values do not update when a design token changes. Theme and brand updates miss these spots, leaving the interface inconsistent.",
    ),
    (
        "fallow/css-selector-complexity",
        "High-specificity selectors and `!important` override later rules, forcing future style changes to escalate specificity further. Long descendant chains also break easily when markup changes.",
    ),
    (
        "fallow/css-dead-surface",
        "Unused styles still bloat bundles and waste time during redesigns. An unused scoped class usually means the markup changed while the old CSS stayed behind.",
    ),
    (
        "fallow/css-broken-reference",
        "The class or animation name is undefined, so the element silently drops its style or animation. Browsers report no error, leaving the defect visible only on screen.",
    ),
    (
        "fallow/untested-file",
        "No test imports this file directly or transitively. Changes here can break production without failing any test.",
    ),
    (
        "fallow/untested-export",
        "No test reaches this export. Behavior changes can break production callers without failing any test.",
    ),
    (
        "fallow/invalid-threshold-override",
        "An invalid comment leaves the original thresholds in effect for the next function.",
    ),
    (
        "fallow/invalid-suppression-marker",
        "An invalid marker can leave a clone visible or change the range that a suppression covers.",
    ),
    (
        "fallow/code-duplication",
        "Fixing a bug in one instance does not update the others. The instances drift apart, and each one needs separate review and testing.",
    ),
    (
        "fallow/runtime-low-traffic",
        "Production rarely runs this function, yet the team still maintains and tests it. Changing it adds risk for a code path that almost no requests hit.",
    ),
    (
        "fallow/runtime-coverage-unavailable",
        "fallow has no runtime coverage for this function, so it cannot tell whether production executes it. You cannot rely on runtime evidence when deciding whether to keep or delete it.",
    ),
    (
        "fallow/runtime-coverage",
        "Runtime coverage returned an unrecognized verdict for this function. Treat it as missing runtime evidence until fallow can interpret that verdict.",
    ),
    (
        "fallow/coverage-intelligence-delete",
        "Nothing imports this code, production never runs it, and no test reaches it. Keeping it adds noise to every refactor even though nothing depends on it.",
    ),
    (
        "fallow/flag-retirement-candidate",
        "This flag stopped switching real behavior, yet both branches remain in the codebase. Tests and developers still maintain both paths, and a misconfigured flag can re-enable dead code.",
    ),
    (
        "fallow/test-only-branch",
        "Tests execute a branch that production never runs, so passing tests do not prove that production behavior works.",
    ),
];

/// The rationale and the example of one security catalogue category.
struct SecurityCategoryText {
    id: &'static str,
    rationale: &'static str,
    example: &'static str,
}

/// The rationale and an example line of each tainted-sink catalogue category.
/// The example shows a sink from the category's own matcher rows in
/// `crates/security/data/security_matchers.toml`.
const SECURITY_CATEGORY_TEXTS: &[SecurityCategoryText] = &[
    SecurityCategoryText {
        id: "fallow/dangerous-html",
        rationale: "If an attacker controls this value, the browser runs their script in the page (cross-site scripting). fallow does not prove attacker input reaches the sink, so verify the trace first.",
        example: "`element.innerHTML = comment.body;`",
    },
    SecurityCategoryText {
        id: "fallow/template-escape-bypass",
        rationale: "The template engine skips HTML escaping for this value. If an attacker controls it, their markup and script reach the page. Verify the trace before fixing.",
        example: "`return new Handlebars.SafeString(user.bio);`",
    },
    SecurityCategoryText {
        id: "fallow/command-injection",
        rationale: "The shell parses this string, so an attacker who controls any part of it can run arbitrary commands on the server. Verify the trace before fixing.",
        example: "`child_process.exec('convert ' + req.query.file + ' out.png');`",
    },
    SecurityCategoryText {
        id: "fallow/code-injection",
        rationale: "The runtime executes this string as code. If an attacker controls it, they can run arbitrary code with the process's privileges. Verify the trace before fixing.",
        example: "`eval(req.body.expression);`",
    },
    SecurityCategoryText {
        id: "fallow/dynamic-regex",
        rationale: "An attacker who controls the pattern can trigger catastrophic backtracking and block the event loop. Verify the trace before fixing.",
        example: "`new RegExp(req.query.filter);`",
    },
    SecurityCategoryText {
        id: "fallow/redos-regex",
        rationale: "This regular expression can backtrack exponentially on crafted input, letting an attacker block the event loop with a single request.",
        example: "`/^(a+)+$/.test(req.query.name);`",
    },
    SecurityCategoryText {
        id: "fallow/resource-amplification",
        rationale: "Request input controls how much memory the code allocates. A single request with a large value can exhaust process memory.",
        example: "`new Array(Number(req.query.count));`",
    },
    SecurityCategoryText {
        id: "fallow/dynamic-module-load",
        rationale: "If an attacker controls the module path, they choose which code the process loads and runs. Verify the trace before fixing.",
        example: "`require('./plugins/' + req.params.name);`",
    },
    SecurityCategoryText {
        id: "fallow/sql-injection",
        rationale: "The database parses this string as SQL. An attacker who controls part of it can read or modify unauthorized data. Verify the trace before fixing.",
        example: "`db.query('SELECT * FROM users WHERE id = ' + req.params.id);`",
    },
    SecurityCategoryText {
        id: "fallow/ssrf",
        rationale: "The server sends a request to a URL chosen by input. An attacker can reach internal services or cloud metadata endpoints. Verify the trace before fixing.",
        example: "`fetch(req.query.url);`",
    },
    SecurityCategoryText {
        id: "fallow/secret-to-network",
        rationale: "An environment secret leaves the process in a network request. If the destination or payload is unintended, the secret leaks.",
        example: "`fetch(endpoint, { body: process.env.API_KEY });`",
    },
    SecurityCategoryText {
        id: "fallow/path-traversal",
        rationale: "A path containing `../` can escape the intended directory, letting an attacker read or write arbitrary files on the server. Verify the trace before fixing.",
        example: "`fs.readFile(path.join(uploadDir, req.params.name));`",
    },
    SecurityCategoryText {
        id: "fallow/header-injection",
        rationale: "A value containing line breaks can inject extra headers or split the HTTP response, letting an attacker set cookies or alter what the client receives.",
        example: "`res.setHeader('Location', req.query.next);`",
    },
    SecurityCategoryText {
        id: "fallow/open-redirect",
        rationale: "The application redirects users to a URL from input. An attacker can abuse a trusted link on your domain to send users to a phishing page.",
        example: "`res.redirect(req.query.returnTo);`",
    },
    SecurityCategoryText {
        id: "fallow/postmessage-wildcard-origin",
        rationale: "With `*` as the target origin, any page with a reference to the window receives the message, including an attacker's page.",
        example: "`window.parent.postMessage({ token }, '*');`",
    },
    SecurityCategoryText {
        id: "fallow/tls-validation-disabled",
        rationale: "The client accepts any certificate, allowing a network attacker to read and modify traffic without warning.",
        example: "`https.request(url, { rejectUnauthorized: false });`",
    },
    SecurityCategoryText {
        id: "fallow/cleartext-transport",
        rationale: "This connection is unencrypted, so anyone on the network path can read and modify the traffic.",
        example: "`fetch('http://api.example.com/orders');`",
    },
    SecurityCategoryText {
        id: "fallow/electron-unsafe-webpreferences",
        rationale: "Web content in this window gets Node.js access or bypasses the same-origin policy. Any script injected into the page can read local files and run programs.",
        example: "`new BrowserWindow({ webPreferences: { nodeIntegration: true } });`",
    },
    SecurityCategoryText {
        id: "fallow/world-writable-permission",
        rationale: "Mode `0o777` lets any user on the machine modify the file. Another process can tamper with its contents, such as a script the application later runs.",
        example: "`fs.chmodSync(scriptPath, 0o777);`",
    },
    SecurityCategoryText {
        id: "fallow/insecure-temp-file",
        rationale: "Other users can predict a fixed path in a shared temp directory and pre-create or symlink it, causing the application to read or overwrite the wrong file.",
        example: "`fs.writeFileSync('/tmp/report.json', data);`",
    },
    SecurityCategoryText {
        id: "fallow/mysql-multiple-statements",
        rationale: "This connection allows multiple statements per query. Even a minor SQL injection elsewhere can append statements that drop or alter tables.",
        example: "`mysql.createConnection({ host, user, multipleStatements: true });`",
    },
    SecurityCategoryText {
        id: "fallow/permissive-cors",
        rationale: "This policy allows any origin to send credentialed requests. Any site a signed-in user visits can call your API as that user.",
        example: "`app.use(cors({ origin: '*', credentials: true }));`",
    },
    SecurityCategoryText {
        id: "fallow/insecure-cookie",
        rationale: "Without `httpOnly`, page scripts can read the cookie. Without `secure`, the browser sends it over plain HTTP, exposing it on the network.",
        example: "`res.cookie('session', id, { httpOnly: false });`",
    },
    SecurityCategoryText {
        id: "fallow/mass-assignment",
        rationale: "Every property from the request object copies into the target. An attacker can set hidden fields such as a role or owner ID. Verify the trace before fixing.",
        example: "`Object.assign(user, req.body);`",
    },
    SecurityCategoryText {
        id: "fallow/weak-crypto",
        rationale: "The algorithm is chosen at runtime or uses MD5, SHA-1, DES, or RC4. Weak algorithms let attackers forge hashes or decrypt protected data.",
        example: "`crypto.createHash(options.algorithm);`",
    },
    SecurityCategoryText {
        id: "fallow/insecure-randomness",
        rationale: "`Math.random()` and `pseudoRandomBytes` are predictable. Attackers can guess tokens, session IDs, or salts generated with them.",
        example: "`const resetToken = Math.random().toString(36);`",
    },
    SecurityCategoryText {
        id: "fallow/jwt-alg-none",
        rationale: "A token using `alg: none` has no cryptographic signature. Anyone can alter its claims, and a verifier that accepts `none` treats it as valid.",
        example: "`jwt.sign(payload, '', { algorithm: 'none' });`",
    },
    SecurityCategoryText {
        id: "fallow/jwt-verify-missing-algorithms",
        rationale: "Without an `algorithms` allowlist, the token header dictates the verification algorithm, letting an attacker pick one that allows forging a valid token.",
        example: "`jwt.verify(token, publicKey, { audience: 'api' });`",
    },
    SecurityCategoryText {
        id: "fallow/deprecated-cipher",
        rationale: "`createCipher` derives keys without a salt or random IV, so identical inputs produce identical ciphertext and keys are easy to brute-force. Node.js removed it.",
        example: "`crypto.createCipher('aes-256-cbc', password);`",
    },
    SecurityCategoryText {
        id: "fallow/unsafe-buffer-alloc",
        rationale: "Uninitialized buffers contain leftover process memory until overwritten. Sending the buffer before filling it can leak earlier data such as secrets.",
        example: "`const buffer = Buffer.allocUnsafe(size);`",
    },
    SecurityCategoryText {
        id: "fallow/unsafe-deserialization",
        rationale: "The parser can instantiate objects or execute code from untrusted input. An attacker who controls the input can run code in the process. Verify the trace before fixing.",
        example: "`yaml.load(req.body.config);`",
    },
    SecurityCategoryText {
        id: "fallow/angular-trusted-html",
        rationale: "This call disables Angular's sanitizer for the value. If an attacker controls it, their script runs in the page. Verify the trace before fixing.",
        example: "`this.sanitizer.bypassSecurityTrustHtml(comment.body);`",
    },
    SecurityCategoryText {
        id: "fallow/nextjs-open-redirect",
        rationale: "The route redirects users to a URL from input. An attacker can abuse a trusted link on your domain to send users to a phishing page.",
        example: "`redirect(request.nextUrl.searchParams.get('next'));`",
    },
    SecurityCategoryText {
        id: "fallow/react-router-open-redirect",
        rationale: "The loader or action redirects users to a URL from input. An attacker can abuse a trusted link on your domain to send users to a phishing page.",
        example: "`return redirect(new URL(request.url).searchParams.get('next') ?? '/');`",
    },
    SecurityCategoryText {
        id: "fallow/remix-open-redirect",
        rationale: "The handler redirects users to a URL from input. An attacker can abuse a trusted link on your domain to send users to a phishing page.",
        example: "`return createRedirectResponse(new URL(request.url).searchParams.get('next') ?? '/');`",
    },
    SecurityCategoryText {
        id: "fallow/dom-document-write",
        rationale: "The browser parses the written string as HTML. If an attacker controls it, their script runs in the page. Verify the trace before fixing.",
        example: "`document.write(location.hash.slice(1));`",
    },
    SecurityCategoryText {
        id: "fallow/jquery-html",
        rationale: "jQuery parses the string as HTML and runs embedded scripts. If an attacker controls it, their script runs in the page. Verify the trace before fixing.",
        example: "`$('#preview').html(comment.body);`",
    },
    SecurityCategoryText {
        id: "fallow/route-send-file",
        rationale: "The route serves a file from an input-controlled path. Using `../` in the path, an attacker can download arbitrary files from the server.",
        example: "`res.sendFile(req.params.file, { root: 'public' });`",
    },
    SecurityCategoryText {
        id: "fallow/webview-injection",
        rationale: "The WebView executes this string as a script in the loaded page. If an attacker controls it, their code runs with access to the app bridge.",
        example: "`webViewRef.current.injectJavaScript(message.script);`",
    },
    SecurityCategoryText {
        id: "fallow/prototype-pollution",
        rationale: "A key such as `__proto__` in input can modify `Object.prototype` globally, letting attackers inject properties that checks elsewhere read.",
        example: "`_.merge(settings, req.body);`",
    },
    SecurityCategoryText {
        id: "fallow/zip-slip",
        rationale: "An archive entry containing `../` can extract outside the target directory, allowing a crafted archive to overwrite application files.",
        example: "`zip.extractAllTo(targetDir, true);`",
    },
    SecurityCategoryText {
        id: "fallow/nosql-injection",
        rationale: "Passing a raw request object as a query filter lets attackers send operators like `$ne` to match unauthorized records, such as bypassing a password check.",
        example: "`users.findOne(req.body);`",
    },
    SecurityCategoryText {
        id: "fallow/ssti",
        rationale: "The template engine compiles a template built from input, letting an attacker run arbitrary template expressions on the server.",
        example: "`ejs.render('<h1>' + req.query.title + '</h1>');`",
    },
    SecurityCategoryText {
        id: "fallow/xxe",
        rationale: "An XML parser that resolves external entities can read local files or make server-side requests from a crafted XML document.",
        example: "`libxmljs.parseXml(req.body, { noent: true });`",
    },
    SecurityCategoryText {
        id: "fallow/secret-pii-log",
        rationale: "Logs are retained longer and shared more widely than application data. Writing secrets or personal data to logs exposes them to everyone with log access.",
        example: "`console.log('login', req.body.password);`",
    },
    SecurityCategoryText {
        id: "fallow/xpath-injection",
        rationale: "The XPath engine parses this string as a query. An attacker who controls part of it can select unintended nodes, such as bypassing a login check.",
        example: "`xpath.select(\"//user[name='\" + req.query.name + \"']\", doc);`",
    },
    SecurityCategoryText {
        id: "fallow/llm-call-injection",
        rationale: "Request input flows into the prompt, allowing an attacker to inject instructions that hijack model behavior, leak the system prompt, or trigger tools.",
        example: "`openai.chat.completions.create({ messages: [{ role: 'user', content: req.body.q }] });`",
    },
];

/// The "Why it matters" text of the rule with id `id`, when it has one of
/// its own.
#[must_use]
pub fn rule_rationale(id: &str) -> Option<&'static str> {
    RULE_RATIONALES
        .iter()
        .find(|(rule, _)| *rule == id)
        .map(|(_, rationale)| *rationale)
        .or_else(|| security_category_text(id).map(|text| text.rationale))
}

/// The example line of a tainted-sink catalogue category.
#[must_use]
pub fn security_category_example(id: &str) -> Option<&'static str> {
    security_category_text(id).map(|text| text.example)
}

fn security_category_text(id: &str) -> Option<&'static SecurityCategoryText> {
    SECURITY_CATEGORY_TEXTS.iter().find(|text| text.id == id)
}
