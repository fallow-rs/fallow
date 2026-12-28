use std::path::Path;

use fallow_types::results::LowSignalTestCategory;

use super::{TestSignal, classify};

fn run_default(source: &str) -> Vec<TestSignal> {
    let default: Vec<_> = LowSignalTestCategory::ALL
        .iter()
        .copied()
        .filter(|category| *category != LowSignalTestCategory::UnguardedAssertionLoop)
        .collect();
    classify(source, Path::new("src/example.test.ts"), &default)
}

fn run_all(source: &str) -> Vec<TestSignal> {
    classify(
        source,
        Path::new("src/example.test.ts"),
        LowSignalTestCategory::ALL,
    )
}

#[test]
fn empty_test_body_flags_empty_callbacks_and_modifiers() {
    let src = r"
it('empty arrow', () => {});
test('empty async arrow', async () => {});
test('empty function', function() {});
it.only('focused empty', () => {});
test.concurrent('concurrent empty', async () => {});
it('comment only', () => { /* nothing here */ });
";
    let findings = run_default(src);
    assert_eq!(findings.len(), 6, "{findings:?}");
    for finding in &findings {
        assert_eq!(finding.category, LowSignalTestCategory::EmptyTestBody);
        assert_eq!(finding.evidence, "empty test body");
    }
}

#[test]
fn empty_test_body_skips_todo_and_skipped_tests() {
    let src = r"
it.todo('todo test');
it.skip('skipped arrow', () => {});
test.skip('skipped async', async () => {});
test.fixme('fixme empty', () => {});
xit('xit empty', () => {});
xtest('xtest empty', () => {});
test('options skip', { skip: true }, () => {});
test('options todo', { todo: true }, () => {});
describe.skip('skipped suite', () => {
  it('inside skipped suite', () => {});
});
";
    assert!(run_default(src).is_empty());
}

#[test]
fn empty_test_body_falls_back_to_smoke_when_only_smoke_enabled() {
    let findings = classify(
        "it('empty', () => {});\n",
        Path::new("a.test.ts"),
        &[LowSignalTestCategory::Smoke],
    );
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].category, LowSignalTestCategory::Smoke);
    assert_eq!(findings[0].evidence, "no assertion");
}

#[test]
fn zero_assertions_negative_controls_for_type_throws_and_snapshots() {
    let src = r"
import { throws } from 'node:assert';

it('type assertion with expectTypeOf', () => {
  expectTypeOf(value).toEqualTypeOf<string>();
});
it('type assertion with assertType', () => {
  assertType<string>(value);
});
it('node assert throws', () => {
  throws(() => parse('bad'));
});
it('vitest toThrow', () => {
  expect(() => parse('bad')).toThrow();
});
it('snapshot assertion', () => {
  expect(render()).toMatchSnapshot();
});
it('inline snapshot assertion', () => {
  expect(render()).toMatchInlineSnapshot(`'ok'`);
});
";
    assert!(run_default(src).is_empty());
}

#[test]
fn discarded_test_result_flags_bare_expect_and_modifier_chains() {
    let src = r"
it('bare expect', () => {
  expect(compute(1));
});
it('bare expect.soft', () => {
  expect.soft(compute(1));
});
it('bare chai.expect', () => {
  chai.expect(compute(1));
});
it('modifier-only not', () => {
  expect(compute(1)).not;
});
it('modifier-only resolves', () => {
  expect(promise).resolves;
});
it('property-only expect.element', () => {
  expect.element(el).toBeVisible;
});
it('concise arrow bare expect', () => expect(compute(1)));
";
    let findings = run_default(src);
    assert_eq!(findings.len(), 7, "{findings:?}");
    for finding in &findings {
        assert_eq!(finding.category, LowSignalTestCategory::DiscardedTestResult);
        assert_eq!(finding.evidence, "expect() without matcher");
    }
}

#[test]
fn discarded_test_result_flags_unawaited_async_assertions() {
    let src = r"
import { rejects, doesNotReject } from 'node:assert';

it('unawaited resolves', async () => {
  expect(fetchUser()).resolves.toEqual({ id: 1 });
});
it('unawaited rejects', async () => {
  expect(fail()).rejects.toThrow('boom');
});
it('unawaited poll', async () => {
  expect.poll(() => ready()).toBe(true);
});
it('unawaited element', async () => {
  expect.element(button).toBeVisible();
});
it('unawaited assert.rejects', async () => {
  assert.rejects(async () => fail());
});
it('unawaited assert.doesNotReject', async () => {
  assert.doesNotReject(async () => ok());
});
it('unawaited imported rejects', async () => {
  rejects(async () => fail());
});
it('unawaited imported doesNotReject', async () => {
  doesNotReject(async () => ok());
});
";
    let findings = run_default(src);
    assert_eq!(findings.len(), 8, "{findings:?}");
    let evidences: Vec<&str> = findings.iter().map(|f| f.evidence.as_str()).collect();
    assert_eq!(
        evidences,
        vec![
            "unawaited expect().resolves.toEqual()",
            "unawaited expect().rejects.toThrow()",
            "unawaited expect.poll().toBe()",
            "unawaited expect.element().toBeVisible()",
            "unawaited assert.rejects()",
            "unawaited assert.doesNotReject()",
            "unawaited assert.rejects()",
            "unawaited assert.doesNotReject()",
        ]
    );
    assert!(
        findings
            .iter()
            .all(|f| f.category == LowSignalTestCategory::DiscardedTestResult)
    );
}

#[test]
fn discarded_test_result_negative_controls() {
    let src = r"
import { rejects } from 'node:assert';

it('awaited resolves', async () => {
  await expect(fetchUser()).resolves.toEqual({ id: 1 });
});
it('returned resolves', () => {
  return expect(fetchUser()).resolves.toEqual({ id: 1 });
});
it('concise arrow returned resolves', () => expect(fetchUser()).resolves.toEqual({ id: 1 }));
it('assigned and awaited', async () => {
  const pending = expect(fetchUser()).resolves.toEqual({ id: 1 });
  await pending;
});
it('promise all', async () => {
  await Promise.all([
    expect(fetchUser()).resolves.toEqual({ id: 1 }),
    expect(fail()).rejects.toThrow(),
  ]);
});
it('chained then', () => {
  return expect(fetchUser()).resolves.toEqual({ id: 1 }).then(() => {});
});
it('awaited assert.rejects', async () => {
  await assert.rejects(async () => fail());
  await rejects(async () => fail());
});
it('chai property assertion', () => {
  expect(flag).to.be.true;
});
it('sync assertion', () => {
  expect(compute(1)).toBe(2);
});
it('explicit void', () => {
  void expect(fetchUser()).resolves.toEqual({ id: 1 });
  expect(1).toBe(1);
});
it('local helper arrow returning expect', () => {
  const expectParsed = (s: string) => expect(parse(s));
  expectParsed('1').toBe(1);
});
";
    assert!(run_default(src).is_empty());
}

#[test]
fn unguarded_assertion_loop_is_opt_in_only() {
    let src = r"
it('loops without guard', () => {
  for (const item of items) {
    expect(item).toBe(1);
  }
});
it('forEach without guard', () => {
  items.forEach((item) => {
    expect(item).toBe(1);
  });
});
it('classic for without guard', () => {
  for (let i = 0; i < items.length; i++) {
    expect(items[i]).toBe(1);
  }
});
it('while without guard', () => {
  while (hasNext()) {
    expect(next()).toBe(1);
  }
});
";
    assert!(
        run_default(src).is_empty(),
        "unguarded-assertion-loop must stay off unless explicitly opted in"
    );

    let findings = run_all(src);
    assert_eq!(findings.len(), 4, "{findings:?}");
    for finding in &findings {
        assert_eq!(
            finding.category,
            LowSignalTestCategory::UnguardedAssertionLoop
        );
    }
}

#[test]
fn unguarded_assertion_loop_negative_controls() {
    let src = r"
it('has assertion outside loop', () => {
  expect(items.length).toBeGreaterThan(0);
  for (const item of items) {
    expect(item).toBe(1);
  }
});
it('has expect.assertions guard', () => {
  expect.assertions(2);
  for (const item of items) {
    expect(item).toBe(1);
  }
});
it('has expect.hasAssertions guard', () => {
  expect.hasAssertions();
  items.forEach((item) => {
    expect(item).toBe(1);
  });
});
it('iterates over non-empty array literal', () => {
  for (const item of [1, 2, 3]) {
    expect(item).toBeGreaterThan(0);
  }
});
it('forEach over non-empty array literal', () => {
  [1, 2].forEach((item) => {
    expect(item).toBeGreaterThan(0);
  });
});
it('do-while executes at least once', () => {
  do {
    expect(getValue()).toBe(1);
  } while (false);
});
";
    assert!(run_all(src).is_empty());
}
