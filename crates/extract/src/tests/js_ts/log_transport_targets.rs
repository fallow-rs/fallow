//! Packages that pino loads by the name in a `target` option (issue #7227).

use crate::tests::parse_ts as parse_source;

fn package_refs(source: &str) -> Vec<String> {
    parse_source(source).package_path_references().to_vec()
}

#[test]
fn target_in_a_constant_or_a_helper_credits_its_package() {
    let source = r"
        import type { LoggerOptions } from 'pino';
        const PRETTY = 'pino-pretty';
        const loki = { target: 'pino-loki', options: {} };
        const FILE = 'pino-roll';
        const build = (dev: boolean): LoggerOptions['transport'] =>
            dev ? { target: PRETTY } : { targets: [loki, { target: '@acme/transport/worker' }] };
        const either = { target: process.env.DEV ? PRETTY : FILE };
        const file = { target: './local-transport.js' };
        const proxy = { target: 'https://example.com' };
        const other = { name: 'not-a-target' };
    ";
    let mut packages = package_refs(source);
    packages.sort_unstable();
    assert_eq!(
        packages,
        ["@acme/transport", "pino-loki", "pino-pretty", "pino-roll"]
    );
}

#[test]
fn target_in_the_options_of_a_framework_that_wraps_pino_credits_its_package() {
    for options in [
        "f({ logger: { transport: { targets: [{ target: 'pino-pretty' }] } } });",
        "const transport = { target: 'pino-pretty' }; f({ logger: { transport } });",
        "const make = () => ({ target: 'pino-pretty' }); f({ logger: { transport: make() } });",
    ] {
        let source = format!("import f from 'fastify'; {options}");
        assert_eq!(package_refs(&source), ["pino-pretty"], "{source}");
    }
}

/// The left side of `&&` never is the value of the target.
#[test]
fn guard_of_a_target_credits_nothing() {
    let source = "import pino from 'pino'; const dev = 'redis';
        pino({ transport: pick({ target: dev && 'pino-pretty' }) });";
    assert_eq!(package_refs(source), ["pino-pretty"]);
}

#[test]
fn target_that_names_no_transport_credits_nothing() {
    for source in [
        "import { build } from './build'; build({ transport: { target: 'pino-pretty' } });",
        "import pino from 'pino'; pino().info({ target: 'redis', at: { target: 'redis' } });",
        "import pino from 'pino'; pino().info({ transport: { targets: [{ target: 'redis' }] } });",
        "import f from 'fastify'; f().get('/', () => ({ targets: [{ target: 'redis' }] }));",
    ] {
        assert!(package_refs(source).is_empty(), "{source}");
    }
}
