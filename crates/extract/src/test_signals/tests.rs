use std::path::Path;

use super::{LowSignalTestCategory, TestSignal, classify};

fn run(source: &str) -> Vec<TestSignal> {
    classify(
        source,
        Path::new("src/example.test.ts"),
        LowSignalTestCategory::ALL,
    )
}

#[test]
fn duplicate_table_case_ignores_comments_and_layout_outside_literals() {
    let src = "
it.each([
  [1, /* first */ 'a b', `x`],
  [ 1,'a b' , // same row
    `x` ],
  [1, 'ab', `x`],
])('row %s', (n, s, t) => {
  expect(run(n, s, t)).toBe(true);
});
";
    let findings = run(src);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(
        findings[0].category,
        LowSignalTestCategory::DuplicateTableCase
    );
    assert_eq!(findings[0].evidence, "row 2 repeats row 1");
    assert_eq!(findings[0].line, 4);
}

#[test]
fn smoke_no_assertion() {
    let src = r"
describe('checkout', () => {
  it('runs without crashing', () => {
    const total = 1 + 2;
    void total;
  });
});
";
    let findings = run(src);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].category, LowSignalTestCategory::Smoke);
    assert_eq!(findings[0].evidence, "no assertion");
    assert_eq!(findings[0].line, 3);
    assert_eq!(findings[0].col, 2);
    assert_eq!(
        findings[0].title_path,
        vec![
            Some("checkout".to_string()),
            Some("runs without crashing".to_string()),
        ]
    );
}

#[test]
fn smoke_only_weak_matchers() {
    let src = r"
it('renders', () => {
  expect(result).toBeDefined();
  expect(() => run()).not.toThrow();
  expect(value).toBeTruthy();
  expect(other).not.toBeNull();
  expect(another).not.toBeUndefined();
});
";
    let findings = run(src);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].category, LowSignalTestCategory::Smoke);
    assert_eq!(
        findings[0].evidence,
        "only not.toBeNull, not.toBeUndefined, not.toThrow, toBeDefined, toBeTruthy"
    );
}

#[test]
fn smoke_expect_assertions_does_not_count_as_assertion() {
    let src = r"
it('counts assertions only', () => {
  expect.assertions(1);
  expect.hasAssertions();
});
";
    let findings = run(src);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].category, LowSignalTestCategory::Smoke);
    assert_eq!(findings[0].evidence, "no assertion");
}

#[test]
fn smoke_negative_real_matcher() {
    let src = r"
it('checks value', () => {
  expect(result).toBeDefined();
  expect(result).toBe(42);
});
";
    assert!(run(src).is_empty());
}

#[test]
fn smoke_negative_custom_expect_and_assert_helpers() {
    let src = r"
it('uses custom expect helper', () => {
  expectValidUser(user);
});
it('uses custom assert helper', () => {
  assertRendered();
});
it('uses node assert', () => {
  assert.strictEqual(1, 1);
});
it('uses should chain', () => {
  value.should.equal(1);
});
";
    assert!(run(src).is_empty());
}

#[test]
fn smoke_negative_same_file_helper_with_expect() {
    let src = r"
function checkResult(x: number) {
  expect(x).toBe(1);
}
const verifyOutput = (x: number) => {
  expect(x).toEqual({ ok: true });
};
it('calls declaration helper', () => {
  checkResult(1);
});
it('calls arrow helper', () => {
  verifyOutput(1);
});
";
    assert!(run(src).is_empty());
}

#[test]
fn smoke_negative_type_test_with_ts_expect_error() {
    let src = r"
it('rejects a number', () => {
  // @ts-expect-error a number is not a string
  takesString(1);
});
";
    assert!(run(src).is_empty());
}

#[test]
fn smoke_negative_chai_property_assertion() {
    let src = r"
it('is enabled', () => {
  expect(flag).to.be.true;
});
";
    assert!(run(src).is_empty());
}

#[test]
fn smoke_negative_test_context_assertions() {
    let src = r"
test('ava style', (t) => {
  t.is(add(1, 2), 3);
});
test('node test style', (t) => {
  t.assert.equal(add(1, 2), 3);
});
it('chai assert namespace', () => {
  chai.assert.equal(add(1, 2), 3);
});
";
    assert!(run(src).is_empty());
}

#[test]
fn smoke_reports_a_ts_expect_error_outside_the_test() {
    let src = r"
// @ts-expect-error a number is not a string
takesString(1);
it('does nothing', () => {
  run();
});
";
    let findings = run(src);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].category, LowSignalTestCategory::Smoke);
}

#[test]
fn smoke_negative_named_assert_imports_and_chai_expect() {
    let src = r"
import { strictEqual } from 'node:assert';
import { assert as check } from 'chai';
test('sum', () => strictEqual(add(1, 2), 3));
test('chai assert alias', () => {
  check.equal(add(1, 2), 3);
});
test('chai namespace expect', () => {
  chai.expect(add(1, 2)).to.equal(3);
});
";
    assert!(run(src).is_empty());
}

#[test]
fn smoke_negative_property_assertion_in_helper_and_expression_body() {
    let src = r"
function verify(x) {
  expect(x).to.be.true;
}
it('helper', () => verify(flag));
it('expression body', () => expect(flag).to.be.true);
";
    assert!(run(src).is_empty());
}

#[test]
fn smoke_positive_uncalled_poll_and_element_matchers() {
    let src = r"
test('element', () => {
  expect.element(status).toBeVisible;
});
test('poll', () => {
  expect.poll(() => count).toBe;
});
";
    let findings = run(src);
    assert_eq!(findings.len(), 2);
    assert!(
        findings
            .iter()
            .all(|finding| finding.category == LowSignalTestCategory::DiscardedTestResult)
    );
    let smoke_only = classify(
        src,
        Path::new("src/example.test.ts"),
        &[LowSignalTestCategory::Smoke],
    );
    assert_eq!(smoke_only.len(), 2);
    assert!(
        smoke_only
            .iter()
            .all(|finding| finding.category == LowSignalTestCategory::Smoke)
    );
}

#[test]
fn node_test_subtests_are_tests_and_their_parent_is_a_suite() {
    let src = r"
test('parent', async (t) => {
  await t.test('child', () => {
    run();
  });
});
";
    let findings = run(src);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].category, LowSignalTestCategory::Smoke);
    assert_eq!(
        findings[0].title_path,
        vec![Some("parent".to_string()), Some("child".to_string())]
    );
    assert_eq!(findings[0].line, 3);
}

#[test]
fn tests_skipped_through_an_options_object_are_ignored() {
    let src = r"
test('disabled', { skip: true }, () => {});
it('todo', { todo: 'later' }, () => {});
test('enabled', { skip: false }, () => {});
";
    let findings = run(src);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].title_path, vec![Some("enabled".to_string())]);
}

#[test]
fn wall_clock_perf_negative_for_constant_dates() {
    let src = r"
it('orders dates', () => {
  expect(new Date('2020-01-02').getTime() - new Date('2020-01-01').getTime()).toBeGreaterThan(0);
  expect(+new Date(5) - +new Date(1)).toBeGreaterThan(0);
});
";
    assert!(run(src).is_empty());
}

#[test]
fn duplicate_table_case_keeps_regex_whitespace() {
    let src = r"
it.each([/a b/, /ab/])('matches %s', (pattern) => {
  expect(pattern.test('ab')).toBe(true);
});
";
    assert!(run(src).is_empty());
}

#[test]
fn callback_double_exemption_follows_the_binding() {
    let src = r"
test('a', () => {
  const spy = vi.fn();
  run(spy);
  expect(spy).toHaveBeenCalled();
});
test('b', () => {
  const spy = vi.spyOn(api, 'load');
  run();
  expect(spy).toHaveBeenCalled();
});
";
    let findings = run(src);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].category, LowSignalTestCategory::MockCallMirror);
    assert_eq!(findings[0].title_path, vec![Some("b".to_string())]);
}

#[test]
fn byte_order_mark_does_not_shift_the_column() {
    let findings = run("\u{feff}it('empty', () => {});\n");
    assert_eq!(findings.len(), 1);
    assert_eq!((findings[0].line, findings[0].col), (1, 0));
}

#[test]
fn real_timer_evidence_is_one_line() {
    let src = r"
it('waits', async () => {
  await page
    .waitForTimeout(20);
  expect(1).toBe(1);
});
";
    let findings = run(src);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].evidence, "page.waitForTimeout");
}

#[test]
fn mock_call_mirror_positive() {
    let src = r"
test('calls logger', () => {
  run();
  expect(logger.info).toHaveBeenCalledWith('done');
  expect(logger.info).toHaveBeenCalledTimes(1);
});
";
    let findings = run(src);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].category, LowSignalTestCategory::MockCallMirror);
    assert_eq!(
        findings[0].evidence,
        "only call assertions: toHaveBeenCalledTimes, toHaveBeenCalledWith"
    );
}

#[test]
fn mock_call_mirror_vitest_only_call_matchers() {
    let src = r"
import { expect, test, vi } from 'vitest';

test('M01 toHaveBeenCalledWith', () => {
  const onSave = vi.fn();
  onSave('saved');
  expect(onSave).toHaveBeenCalledWith('saved');
});

test('M02 toHaveBeenCalledOnce', () => {
  const onSave = vi.fn();
  onSave('saved');
  expect(onSave).toHaveBeenCalledOnce();
});

test('M03 toHaveBeenCalledExactlyOnceWith', () => {
  const onSave = vi.fn();
  onSave('saved');
  expect(onSave).toHaveBeenCalledExactlyOnceWith('saved');
});

test('M04 toHaveBeenCalledBefore', () => {
  const first = vi.fn();
  const second = vi.fn();
  first();
  second();
  expect(first).toHaveBeenCalledBefore(second);
});

test('M05 toHaveBeenCalledAfter', () => {
  const first = vi.fn();
  const second = vi.fn();
  first();
  second();
  expect(second).toHaveBeenCalledAfter(first);
});

test('negative: callback double passed to SUT with toHaveBeenCalledOnce', () => {
  const onSave = vi.fn();
  saveForm({ onSave });
  expect(onSave).toHaveBeenCalledOnce();
});

test('negative: value assertion alongside toHaveBeenCalledExactlyOnceWith', () => {
  const onSave = vi.fn();
  const res = onSave('saved');
  expect(onSave).toHaveBeenCalledExactlyOnceWith('saved');
  expect(res).toBeUndefined();
});
";
    assert_eq!(
        mirror_titles(&run(src)),
        vec![
            "M01 toHaveBeenCalledWith",
            "M02 toHaveBeenCalledOnce",
            "M03 toHaveBeenCalledExactlyOnceWith",
            "M04 toHaveBeenCalledBefore",
            "M05 toHaveBeenCalledAfter",
        ]
    );
}

#[test]
fn mock_call_mirror_negative_with_value_or_helper_assertion() {
    let src = r"
test('checks call and result', () => {
  const out = run();
  expect(logger.info).toHaveBeenCalledWith('done');
  expect(out).toBe(true);
});
test('checks call and custom helper', () => {
  run();
  expect(logger.info).toHaveBeenCalled();
  expectValidState();
});
test('checks call and Vitest Browser element', async () => {
  run();
  await expect.element(page.getByRole('status')).toHaveTextContent('Ready');
  expect(logger.info).toHaveBeenCalled();
});
";
    assert!(run(src).is_empty());
}

#[test]
fn mock_call_mirror_negative_for_a_callback_double_of_the_test() {
    let src = r"
let onSettled;
beforeEach(() => {
  onSettled = jest.fn();
});
test('refetches twice', async () => {
  const queryFn = vi.fn().mockReturnValue('data');
  await client.refetch(queryFn);
  expect(queryFn).toHaveBeenCalledTimes(2);
});
test('calls the settled callback', () => {
  run({ onSettled });
  expect(onSettled).toHaveBeenCalledWith('done');
});
";
    assert!(run(src).is_empty());
}

/// The titles of the `mock-call-mirror` findings, in source order.
fn mirror_titles(findings: &[TestSignal]) -> Vec<String> {
    findings
        .iter()
        .filter(|finding| finding.category == LowSignalTestCategory::MockCallMirror)
        .filter_map(|finding| finding.title_path.last().cloned().flatten())
        .collect()
}

#[test]
fn mock_call_mirror_exempts_a_double_only_when_the_code_receives_it() {
    let src = r"
function makeDouble(implementation) {
  return vi.fn(implementation);
}
const makeArrowDouble = () => vi.fn().mockReturnValue(1);
let shared;
beforeEach(() => {
  shared = vi.fn();
});
test('inline double handed to the code', () => {
  const onSave = vi.fn();
  render({ onSave });
  expect(onSave).toHaveBeenCalledWith('saved');
});
test('factory double handed to the code', () => {
  const onSave = makeDouble();
  render({ onSave });
  expect(onSave).toHaveBeenCalledWith('saved');
});
test('arrow factory double handed to the code', () => {
  const onSave = makeArrowDouble().mockName('save');
  render([onSave]);
  expect(onSave).toHaveBeenCalled();
});
test('double called from a wrapper that the code receives', () => {
  const onSave = vi.fn();
  render({ onSave: (value) => onSave(value) });
  expect(onSave).toHaveBeenCalledWith('saved');
});
test('double configured in the value handed to the code', () => {
  const getNext = vi.fn();
  render({ getNext: getNext.mockImplementation((last) => last + 1) });
  getNext.mockClear();
  expect(getNext).toHaveBeenCalledTimes(0);
});
test('inline double that only the test calls', () => {
  const onSave = vi.fn();
  onSave.mockReturnValue(1);
  onSave('saved');
  expect(onSave).toHaveBeenCalledWith('saved');
});
test('factory double that only the test calls', () => {
  const onSave = makeDouble();
  onSave('saved');
  expect(onSave).toHaveBeenCalledWith('saved');
});
test('shared double that no code receives', () => {
  shared('saved');
  expect(shared).toHaveBeenCalledTimes(1);
});
";
    assert_eq!(
        mirror_titles(&run(src)),
        vec![
            "inline double that only the test calls",
            "factory double that only the test calls",
            "shared double that no code receives",
        ]
    );
}

#[test]
fn mock_call_mirror_recognizes_conditional_and_fallback_double_factories() {
    let src = r"
function makeConditionalDouble(implementation) {
  return implementation === undefined ? vi.fn() : vi.fn(implementation);
}
const makeConditionalArrow = (flag) => (flag ? vi.fn() : jest.fn());
function makeNullishFallbackDouble(existing) {
  return existing ?? vi.fn();
}
function makeOrFallbackDouble(existing) {
  return existing || vi.fn();
}
function makeMaybeReal(flag) {
  return flag ? vi.fn() : realHandler;
}
test('conditional factory double handed to the code', () => {
  const onSave = makeConditionalDouble();
  render({ onSave });
  expect(onSave).toHaveBeenCalledWith('saved');
});
test('conditional arrow double handed to the code', () => {
  const onSave = makeConditionalArrow(true);
  render({ onSave });
  expect(onSave).toHaveBeenCalledWith('saved');
});
test('nullish fallback factory double handed to the code', () => {
  const onSave = makeNullishFallbackDouble();
  render({ onSave });
  expect(onSave).toHaveBeenCalledWith('saved');
});
test('logical or fallback factory double handed to the code', () => {
  const onSave = makeOrFallbackDouble();
  render({ onSave });
  expect(onSave).toHaveBeenCalledWith('saved');
});
test('conditional factory double that only the test calls', () => {
  const onSave = makeConditionalDouble();
  onSave('saved');
  expect(onSave).toHaveBeenCalledWith('saved');
});
test('fallback factory double that only the test calls', () => {
  const onSave = makeNullishFallbackDouble();
  onSave('saved');
  expect(onSave).toHaveBeenCalledWith('saved');
});
test('mixed conditional branch is not treated as a double factory', () => {
  const onSave = makeMaybeReal(true);
  render({ onSave });
  expect(onSave).toHaveBeenCalledWith('saved');
});
";
    assert_eq!(
        mirror_titles(&run(src)),
        vec![
            "conditional factory double that only the test calls",
            "fallback factory double that only the test calls",
            "mixed conditional branch is not treated as a double factory",
        ]
    );
}

#[test]
fn mock_call_mirror_reports_a_double_that_the_test_only_calls_itself() {
    let src = r"
const shared = vi.fn();
describe('A', () => {
  const make = () => vi.fn();
});
describe('B', () => {
  const make = () => vi.spyOn(console, 'log');
  test('factory name of another suite', () => {
    const cb = make();
    [1].forEach(cb);
    expect(cb).toHaveBeenCalled();
  });
});
test('mocked wrapper', () => {
  const cb = vi.fn();
  vi.mocked(cb).mockClear();
  cb();
  expect(cb).toHaveBeenCalled();
});
test('named helper that the test calls', () => {
  const cb = vi.fn();
  function arrange() {
    cb();
  }
  const arrangeArrow = () => {
    cb();
  };
  arrange();
  arrangeArrow();
  expect(cb).toHaveBeenCalled();
});
test('type query and value tests', () => {
  const cb = vi.fn();
  type Fn = typeof cb;
  if (cb) cb();
  const label = `${cb}` + typeof cb;
  cb && cb();
  expect(cb).toHaveBeenCalled();
});
test('constructor call', () => {
  const Ctor = vi.fn();
  new Ctor();
  expect(Ctor).toHaveBeenCalled();
});
test('shared double handed in another test', () => {
  [1].forEach(shared);
  expect(shared).toHaveBeenCalled();
});
test('shared double that this test calls', () => {
  shared.mockClear();
  shared();
  expect(shared).toHaveBeenCalled();
});
";
    assert_eq!(
        mirror_titles(&run(src)),
        vec![
            "factory name of another suite",
            "mocked wrapper",
            "named helper that the test calls",
            "type query and value tests",
            "constructor call",
            "shared double that this test calls",
        ]
    );
}

#[test]
fn mock_call_mirror_exempts_a_double_handed_over_through_a_wrapper() {
    let src = r"
function make() {
  const value = vi.fn();
  return value;
}
test('returned from an arrow helper', () => {
  const cb = vi.fn();
  const get = () => cb.mockReturnValue(3);
  [1].forEach(get());
  expect(cb).toHaveBeenCalled();
});
test('bound', () => {
  const cb = vi.fn();
  [1].forEach(cb.bind(null));
  expect(cb).toHaveBeenCalled();
});
test('sinon behavior', () => {
  const cb = sinon.stub();
  [1].forEach(cb.returnsArg(0));
  expect(cb).toHaveBeenCalled();
});
test('factory that returns a local double', () => {
  const cb = make();
  [1].forEach(cb);
  expect(cb).toHaveBeenCalled();
});
test('type assertions', () => {
  const cb = vi.fn() as ReturnType<typeof vi.fn>;
  [1].forEach(cb);
  expect(cb!).toHaveBeenCalled();
});
test('helper that the code receives', () => {
  const cb = vi.fn();
  function onChange() {
    cb();
  }
  render({ onChange });
  expect(cb).toHaveBeenCalled();
});
test('named function expression as a property', () => {
  const cb = vi.fn();
  render({ onChange: function handle() { cb(); } });
  expect(cb).toHaveBeenCalled();
});
";
    let findings = run(src);
    assert!(mirror_titles(&findings).is_empty(), "{findings:?}");
}

#[test]
fn mock_call_mirror_counts_a_jsx_prop_as_a_handed_double() {
    let src = r"
test('calls onSave', () => {
  const onSave = vi.fn();
  render(<Form onSave={onSave} />);
  expect(onSave).toHaveBeenCalled();
});
";
    let findings = classify(
        src,
        Path::new("src/form.test.tsx"),
        LowSignalTestCategory::ALL,
    );
    assert!(mirror_titles(&findings).is_empty(), "{findings:?}");
}

#[test]
fn mock_call_mirror_reports_a_spy_on_a_collaborator() {
    let src = r"
const fetchSpy = vi.spyOn(api, 'fetch');
const onDone = vi.fn();
test('calls the api', () => {
  load(onDone);
  expect(fetchSpy).toHaveBeenCalledTimes(1);
});
";
    let findings = run(src);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].category, LowSignalTestCategory::MockCallMirror);
}

#[test]
fn real_timer_wait_positive_variants() {
    let src = r"
it('awaits setTimeout promise', async () => {
  await new Promise((resolve) => setTimeout(resolve, 50));
  expect(1).toBe(1);
});
it('awaits sleep', async () => {
  await sleep(50);
  expect(1).toBe(1);
});
it('uses playwright waitForTimeout', async () => {
  await page.waitForTimeout(100);
  expect(1).toBe(1);
});
it('uses cypress numeric wait', () => {
  cy.wait(250);
  expect(1).toBe(1);
});
it('awaits scheduler wait', async () => {
  await scheduler.wait(10);
  expect(1).toBe(1);
});
";
    let findings = run(src);
    assert_eq!(findings.len(), 5);
    assert!(
        findings
            .iter()
            .all(|f| f.category == LowSignalTestCategory::RealTimerWait)
    );
    assert_eq!(findings[1].evidence, "sleep");
    assert_eq!(findings[2].evidence, "page.waitForTimeout");
    assert_eq!(findings[3].evidence, "cy.wait");
    assert_eq!(findings[4].evidence, "scheduler.wait");
}

#[test]
fn real_timer_wait_negative_cypress_alias_and_fake_timers() {
    let cypress_alias = r"
it('waits for network alias', () => {
  cy.wait('@getUsers');
  expect(1).toBe(1);
});
";
    assert!(run(cypress_alias).is_empty());

    let fake_timers_file = r"
vi.useFakeTimers();
it('uses sleep with fake timers', async () => {
  await sleep(50);
  expect(1).toBe(1);
});
";
    assert!(run(fake_timers_file).is_empty());

    let fake_timers_advance = r"
it('advances timers in test body', async () => {
  vi.advanceTimersByTime(50);
  await sleep(50);
  expect(1).toBe(1);
});
";
    assert!(run(fake_timers_advance).is_empty());
    let control = r"
it('waits without advancing timers', async () => {
  await sleep(50);
  expect(1).toBe(1);
});
";
    assert_eq!(run(control).len(), 1);
}

#[test]
fn wall_clock_perf_positive() {
    let src = r"
it('runs fast enough', () => {
  const start = performance.now();
  doWork();
  const elapsed = performance.now() - start;
  expect(elapsed).toBeLessThan(100);
});
it('inline subtraction with Date.now', () => {
  const t0 = Date.now();
  doWork();
  expect(Date.now() - t0).toBeLessThanOrEqual(50);
});
it('uses assert.ok with comparison', () => {
  const start = Date.now();
  doWork();
  assert.ok(Date.now() - start < 200);
});
";
    let findings = run(src);
    assert_eq!(findings.len(), 3);
    assert!(
        findings
            .iter()
            .all(|f| f.category == LowSignalTestCategory::WallClockPerf)
    );
    assert_eq!(findings[0].evidence, "asserts elapsed time: toBeLessThan");
    assert_eq!(
        findings[1].evidence,
        "asserts elapsed time: toBeLessThanOrEqual"
    );
}

#[test]
fn wall_clock_perf_negative_no_ordering_or_fake_system_time() {
    let no_ordering = r"
it('stamps createdAt', () => {
  const now = Date.now();
  const item = createItem(now);
  expect(item.createdAt).toBe(now);
});
";
    assert!(run(no_ordering).is_empty());

    let fake_system_time = r"
vi.setSystemTime(new Date('2026-01-01'));
it('checks elapsed with frozen clock', () => {
  const start = Date.now();
  expect(Date.now() - start).toBeLessThan(10);
});
";
    assert!(run(fake_system_time).is_empty());
}

#[test]
fn duplicate_table_case_positive_and_negative() {
    let src = r"
describe('math', () => {
  it.each([
    [1, 2, 3],
    [2, 3, 5],
    [1, /* repeat */ 2, 3],
  ])('adds %i + %i', (a, b, expected) => {
    expect(a + b).toBe(expected);
  });
});
";
    let findings = run(src);
    assert_eq!(findings.len(), 1);
    assert_eq!(
        findings[0].category,
        LowSignalTestCategory::DuplicateTableCase
    );
    assert_eq!(findings[0].evidence, "row 3 repeats row 1");
    assert_eq!(findings[0].line, 6);
    assert_eq!(findings[0].col, 4);
    assert_eq!(
        findings[0].title_path,
        vec![Some("math".to_string()), Some("adds %i + %i".to_string()),]
    );

    let distinct = r"
it.each([
  ['a b', 1],
  ['ab', 1],
])('keeps spaces inside strings', (s, n) => {
  expect(s.length).toBeGreaterThan(n);
});
";
    assert!(run(distinct).is_empty());
}

#[test]
fn skipped_tests_and_hooks_are_ignored() {
    let src = r"
beforeEach(() => {
  setup();
});
it.skip('skipped smoke', () => {});
it.todo('todo test');
xit('legacy xit', () => {});
xdescribe('skipped suite', () => {
  it('inside skipped suite', () => {});
});
test.describe('playwright suite', () => {
  test('real test', () => {
    expect(1).toBe(1);
  });
});
";
    assert!(run(src).is_empty());
}

#[test]
fn nested_describe_title_path_and_template_literal_null() {
    let src = r"
describe('outer', () => {
  describe(`plain template`, () => {
    const name = 'x';
    it(`dynamic ${name}`, () => {});
  });
});
";
    let findings = run(src);
    assert_eq!(findings.len(), 1);
    assert_eq!(
        findings[0].title_path,
        vec![
            Some("outer".to_string()),
            Some("plain template".to_string()),
            None,
        ]
    );
}

#[test]
fn category_filter_restricts_findings() {
    let src = r"
it('smoke and timer', async () => {
  await sleep(10);
});
";
    let findings = classify(
        src,
        Path::new("a.test.ts"),
        &[LowSignalTestCategory::RealTimerWait],
    );
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].category, LowSignalTestCategory::RealTimerWait);
}

/// The low-signal findings of a fixture that the mutation runner tests share,
/// and the runner test IDs of its tests that ran, from a real Vitest run.
fn shared_fixture(name: &str) -> (Vec<TestSignal>, Vec<String>) {
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets the manifest dir");
    let fixture = Path::new(&manifest_dir)
        .join("../../tools/mutation-runner/test/fixtures/vitest-basic/names");
    let source =
        std::fs::read_to_string(fixture.join(format!("{name}.test.ts"))).expect("read fixture");
    let expected: Vec<String> = serde_json::from_str(
        &std::fs::read_to_string(fixture.join(format!("{name}.json"))).expect("read IDs"),
    )
    .expect("parse IDs");
    let findings = classify(
        &source,
        Path::new(&format!("{name}.test.ts")),
        LowSignalTestCategory::ALL,
    );
    (findings, expected)
}

/// The mutation runner companion names tests at run time, and its test suite
/// checks a real Vitest run of this fixture against the same JSON file
/// (`tools/mutation-runner/test/vitest-low-signal-ids.test.mjs`). So the
/// low-signal test ID and the mutation test ID of each test are equal.
#[test]
fn test_names_match_the_ids_of_a_mutation_dry_run() {
    let (findings, expected) = shared_fixture("low-signal-ids");
    let mut names: Vec<String> = findings
        .iter()
        .map(|finding| finding.test_name.clone().expect("a test name").name)
        .collect();
    names.sort();
    names.dedup();
    let mut expected_sorted = expected;
    expected_sorted.sort();
    assert_eq!(names, expected_sorted);

    let exact = |name: &str| {
        findings
            .iter()
            .filter_map(|finding| finding.test_name.as_ref())
            .find(|test| test.name == name)
            .map(|test| test.exact)
    };
    assert_eq!(exact("cart > adds (2)"), Some(true));
    assert_eq!(exact("gone (2)"), Some(true));
    assert_eq!(exact("row (2)"), Some(true), "the repeated row is one test");
    assert_eq!(
        exact("row"),
        Some(false),
        "a finding on a .each test covers each row"
    );
    assert_eq!(exact("row (3)"), Some(true));
}

#[test]
fn a_test_in_a_loop_or_with_a_computed_title_has_no_exact_id() {
    let src = "
for (const n of [1, 2]) {
  it('loops', () => {});
}
it('loops', () => {});
it(`adds ${1}`, () => {});
it(name, () => {});
it('after', () => {});
";
    let names: Vec<Option<(String, bool)>> = run(src)
        .into_iter()
        .map(|finding| finding.test_name.map(|test| (test.name, test.exact)))
        .collect();
    assert_eq!(
        names,
        vec![
            Some(("loops".to_owned(), false)),
            Some(("loops (2)".to_owned(), false)),
            Some(("adds ${1}".to_owned(), false)),
            None,
            Some(("after".to_owned(), false)),
        ]
    );
}

#[test]
fn a_describe_each_row_has_a_row_and_no_test_name() {
    let src = "
describe.each([[1], [1]])('suite', (n) => {
  it('works', () => {
    expect(n).toBe(1);
  });
});
";
    let findings = run(src);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].table_row, Some(2));
    assert_eq!(findings[0].test_name, None);
}

/// Each test of this fixture follows a case that can move its runner ID: a
/// formatted `.each` title, a branch, a skipped `skipIf` test, a helper that
/// registers its test later, and a skipped suite. Only the last test is
/// exact, and its ID must be a runner ID.
#[test]
fn an_uncertain_test_id_is_never_exact() {
    let (findings, expected) = shared_fixture("low-signal-ids-uncertain");
    let exact: Vec<String> = findings
        .iter()
        .filter_map(|finding| finding.test_name.as_ref())
        .filter(|test| test.exact)
        .map(|test| test.name.clone())
        .collect();
    assert_eq!(exact, vec!["plain".to_owned()]);
    assert!(expected.contains(&exact[0]));
}

#[test]
fn smoke_negative_testing_library_throwing_queries() {
    let src = r"
import { render, screen, within, getByAltText } from '@testing-library/react';
import * as rtl from '@testing-library/react';

function verifyDialogVisible() {
  screen.getByRole('dialog');
}

const topView = renderWithApp(<App />);
function checkTopViewCustomQuery() {
  topView.getByCustomId('x');
}

let sharedView;
beforeEach(() => {
  sharedView = render(<App />);
});

it('uses screen.getBy*', () => {
  render(<App />);
  screen.getByText('Hello');
});

it('uses screen.getAllBy*', () => {
  render(<App />);
  screen.getAllByRole('listitem');
});

it('uses screen.findBy*', async () => {
  render(<App />);
  await screen.findByLabelText('Email');
});

it('uses screen.findAllBy*', async () => {
  render(<App />);
  await screen.findAllByTestId('row');
});

it('uses destructured render getBy*', () => {
  const { getByPlaceholderText } = render(<App />);
  getByPlaceholderText('Search');
});

it('uses destructured render getAllBy*', () => {
  const { getAllByDisplayValue } = render(<App />);
  getAllByDisplayValue('abc');
});

it('uses destructured render findBy* with alias', async () => {
  const { findByRole: findDialog } = render(<App />);
  await findDialog('dialog');
});

it('uses destructured render findAllBy*', async () => {
  const { findAllByTitle } = render(<App />);
  await findAllByTitle('Info');
});

it('uses direct imported throwing query', () => {
  getByAltText(document.body, 'Logo');
});

it('uses namespace screen query', () => {
  rtl.render(<App />);
  rtl.screen.getByRole('dialog');
});

it('uses inline render query', () => {
  render(<App />).getByTestId('root');
});

it('uses inline within query', () => {
  within(document.body).getByText('Inside');
});

it('uses custom render result variable', () => {
  const view = renderWithProviders(<App />);
  view.getByRole('heading');
});

it('uses shared render result variable from beforeEach', () => {
  sharedView.getByText('Ready');
});

it('uses helper calling screen query', () => {
  render(<App />);
  verifyDialogVisible();
});

it('uses helper calling outer render binding', () => {
  checkTopViewCustomQuery();
});

it('wraps throwing query in weak expect', () => {
  render(<App />);
  expect(screen.getByText('Hello')).toBeDefined();
});
";
    let findings = classify(
        src,
        Path::new("src/example.test.tsx"),
        LowSignalTestCategory::ALL,
    );
    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn smoke_still_flags_non_throwing_queries_and_non_testing_library_receivers() {
    let src = r"
import '@testing-library/jest-dom';

function getByText(label: string) {
  return label;
}

it('calls queryBy without assertion', () => {
  render(<App />);
  screen.queryByText('Hello');
  screen.queryAllByRole('button');
});

it('calls Playwright page locator without assertion', async ({ page }) => {
  await page.goto('/home');
  page.getByText('Hello');
  page.getByRole('button');
});

it('calls Playwright nested locator without assertion', async ({ page }) => {
  const panel = page.locator('main');
  panel.getByRole('button');
});

it('calls backend repository findBy without assertion', async () => {
  await userRepo.findByTitle('Admin');
  await roleRepo.getByRole('owner');
});

it('calls unrelated local getByText without assertion', () => {
  getByText('Hello');
});

it('invalidates render binding after reassignment', async () => {
  let view = render(<App />);
  view = repo;
  await view.findById(1);
});

it('does not leak local render binding into another test fixture', () => {
  const fixtureView = render(<App />);
  expect(fixtureView).toBeDefined();
});

it('flags fixture parameter with same name as another test render variable', ({ fixtureView }) => {
  fixtureView.getByRole('button');
});
";
    let findings = classify(
        src,
        Path::new("src/example.test.tsx"),
        LowSignalTestCategory::ALL,
    );
    assert_eq!(findings.len(), 8, "{findings:?}");
    for finding in &findings {
        assert_eq!(finding.category, LowSignalTestCategory::Smoke);
    }
}

#[test]
fn unguarded_assertion_loop_handles_static_tables_throw_guards_and_inner_has_assertions() {
    let src = r"
import { it, expect } from 'vitest';
import { read } from './index.js';
it('fixed', () => { for (const n of [1] as const) expect(n).toBe(1); });
it('table', () => { const ns = [1]; for (const n of ns) expect(n).toBe(1); });
it('for-count', () => { for (let i = 0; i < 3; i++) expect(i).toBeGreaterThanOrEqual(0); });
it('throw', () => {
  const ns = read();
  if (!ns.length) throw Error('empty');
  for (const n of ns) expect(n).toBe(1);
});
it('inner', () => {
  for (const n of read()) {
    expect.hasAssertions();
    expect(n).toBe(1);
  }
});
";
    let findings = run(src);
    let titles: Vec<(&str, LowSignalTestCategory)> = findings
        .iter()
        .map(|f| (f.title_path[0].as_deref().unwrap_or(""), f.category))
        .collect();
    assert_eq!(
        titles,
        vec![("inner", LowSignalTestCategory::UnguardedAssertionLoop)],
        "only inner loop with hasAssertions inside the loop body should warn: {findings:?}"
    );
}

#[test]
fn discarded_result_and_empty_body_edge_cases() {
    let src = r"
import { it, expect } from 'vitest';
import { rejects as check } from 'node:assert/strict';
it('alias', async () => { check(Promise.reject(Error('bad'))); });
it('property', () => { expect(1).toBeTruthy; });
it('unmatched', async () => { await expect(Promise.resolve(1)).resolves; });
it('return', () => { return expect(1); });
it('local', () => {
  function expect(n: number) { if (n !== 1) throw Error('bad'); }
  expect(1);
});
it('semicolon', () => { ; });
";
    let findings = run(src);
    let pairs: Vec<(&str, LowSignalTestCategory)> = findings
        .iter()
        .map(|f| (f.title_path[0].as_deref().unwrap_or(""), f.category))
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("alias", LowSignalTestCategory::DiscardedTestResult),
            ("property", LowSignalTestCategory::DiscardedTestResult),
            ("unmatched", LowSignalTestCategory::DiscardedTestResult),
            ("return", LowSignalTestCategory::DiscardedTestResult),
            ("semicolon", LowSignalTestCategory::EmptyTestBody),
        ],
        "discarded assertions and semicolon-only body must match while shadowed expect passes: {findings:?}"
    );
}

#[test]
fn nested_helper_returning_expect_and_mutated_or_conditional_arrays() {
    let src = r"
import { it, expect } from 'vitest';
it('helper', () => {
  function check(x: number) { return expect(x); }
  check(1).toBe(1);
  expect(2).toBe(2);
});
it('mutated', () => {
  const ns = [1];
  ns.pop();
  for (const n of ns) expect(n).toBe(1);
});
it('conditional', () => {
  let ns: number[] = [];
  if (Math.random() > 0.5) { ns = [1]; }
  for (const n of ns) expect(n).toBe(1);
});
it('logical-assign', () => {
  let ns: number[] = [];
  ns ||= [1];
  for (const n of ns) expect(n).toBe(1);
});
it('logical-rhs', () => {
  let ns: number[] = [];
  Math.random() > 0.5 && (ns = [1]);
  for (const n of ns) expect(n).toBe(1);
});
it('loop-assign', () => {
  let ns: number[] = [];
  for (const _ of getItems()) { ns = [1]; }
  for (const n of ns) expect(n).toBe(1);
});
";
    let findings = run(src);
    let pairs: Vec<(&str, LowSignalTestCategory)> = findings
        .iter()
        .map(|f| (f.title_path[0].as_deref().unwrap_or(""), f.category))
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("mutated", LowSignalTestCategory::UnguardedAssertionLoop),
            ("conditional", LowSignalTestCategory::UnguardedAssertionLoop),
            (
                "logical-assign",
                LowSignalTestCategory::UnguardedAssertionLoop
            ),
            ("logical-rhs", LowSignalTestCategory::UnguardedAssertionLoop),
            ("loop-assign", LowSignalTestCategory::UnguardedAssertionLoop),
        ],
        "nested helper return must pass while mutated and conditional arrays must warn: {findings:?}"
    );
}

fn first_active_test(source: &str) -> Option<(u32, u32)> {
    let file_id = fallow_types::discover::FileId(0);
    crate::parse_source_to_module(file_id, Path::new("a.test.ts"), source, 0, false)
        .test_signals
        .and_then(|facts| facts.first_active_test)
}

/// The categories that a run with every category reports, in source order.
fn reported(source: &str) -> Vec<LowSignalTestCategory> {
    classify(source, Path::new("a.test.ts"), LowSignalTestCategory::ALL)
        .iter()
        .map(|signal| signal.category)
        .collect()
}

#[test]
fn a_should_assertion_inside_expect_is_not_discarded() {
    let source = "it('a', () => { expect(user.name.should.be.eql('x')); });";
    assert_eq!(reported(source), []);
    for complete in [
        "user.should.have.property('name').equal('x')",
        "user.active.should.be.true",
    ] {
        let source = format!("it('a', () => {{ expect({complete}); }});");
        assert_eq!(reported(&source), [], "{complete}");
    }
    for control in ["user.name.eql('x')", "user.name.should.be.eql"] {
        let source = format!("it('a', () => {{ expect({control}); }});");
        assert!(
            reported(&source).contains(&LowSignalTestCategory::DiscardedTestResult),
            "{control}"
        );
    }
}

#[test]
fn a_bare_playwright_skip_leaves_out_the_tests_of_its_suite() {
    let suite = |skip: &str| {
        format!("test.describe('s', () => {{ {skip}; test('a', async () => {{}}); }});")
    };
    for skip in ["test.fixme()", "test.skip()", "test.skip(true, 'later')"] {
        assert_eq!(reported(&suite(skip)), [], "{skip}");
        let file = format!("{skip};\ntest('a', async () => {{}});");
        assert_eq!(reported(&file), [], "{skip} at the top of the file");
    }
    for control in ["test.skip(isMobile, 'later')", "test.slow()"] {
        assert_eq!(
            reported(&suite(control)),
            [LowSignalTestCategory::EmptyTestBody],
            "{control}"
        );
    }
    for control in [
        "test.describe('s', () => { test.fixme(); });\ntest('a', async () => {});",
        "test.describe('s', () => { if (isCi) return; test.skip(); test('a', () => {}); });",
        "import { test } from 'node:test';\ntest.skip();\ntest('a', () => {});",
    ] {
        assert_eq!(
            reported(control),
            [LowSignalTestCategory::EmptyTestBody],
            "{control}"
        );
    }
}

#[test]
fn a_call_of_a_declared_function_without_a_title_is_not_a_test() {
    for declaration in ["declare function", "export function"] {
        let source =
            format!("{declaration} test<T>(callback: (value: T) => void): T;\ntest(() => {{}});");
        assert_eq!(reported(&source), [], "{declaration}");
    }
    let titled =
        "declare function test(title: string, run: () => void): void;\ntest('a', () => {});";
    assert_eq!(reported(titled), [LowSignalTestCategory::EmptyTestBody]);
    let imported = "import { test } from 'node:test';\nfunction it() {}\ntest(() => {});";
    assert_eq!(reported(imported), [LowSignalTestCategory::EmptyTestBody]);
}

#[test]
fn an_empty_test_that_stands_in_for_a_suite_is_not_reported() {
    for source in [
        "describe('s', () => { if (isDev) { it('is skipped', () => {}); return } });",
        "if (!hasDb) it('is skipped', () => {}); else { describe('s', suite); }",
        "if (hasDb) { suite(); } else { it('is skipped', () => {}); }",
    ] {
        assert_eq!(reported(source), [], "{source}");
        assert_eq!(first_active_test(source), None, "{source}");
    }
    let table = "if (isDev) { it.each([1, 1])('a %i', () => {}); }";
    assert_eq!(reported(table), [LowSignalTestCategory::DuplicateTableCase]);
    for control in [
        "if (isDev) { it('a', () => {}); it('b', () => { expect(run()).toBe(1); }); }",
        "if (isDev) { it('a', () => { run(); }); return }",
        "for (const x of xs) { it('a', () => {}); }",
    ] {
        assert_eq!(reported(control).len(), 1, "{control}");
    }
}

#[test]
fn an_unawaited_vitest_assertion_is_not_discarded() {
    let test = "it('a', () => { expect(load()).rejects.toThrow(); });";
    assert_eq!(
        reported(&format!("import {{ expect, it }} from 'vitest';\n{test}")),
        []
    );
    for other in [
        "import { expect, it } from '@jest/globals';",
        "import { vi } from 'vitest';\nimport { expect } from '@playwright/test';",
        "import type { Mock } from 'vitest';",
        "import { type Mock } from 'vitest';",
        "",
    ] {
        assert_eq!(
            reported(&format!("{other}\n{test}")),
            [LowSignalTestCategory::DiscardedTestResult],
            "{other}"
        );
    }
    for discarded in [
        "expect(load())",
        "assert.rejects(load())",
        "onTestFinished(() => { expect(load()).rejects.toThrow(); })",
    ] {
        assert_eq!(
            reported(&format!(
                "import {{ expect, it }} from 'vitest';\nit('a', () => {{ {discarded}; }});"
            )),
            [LowSignalTestCategory::DiscardedTestResult],
            "{discarded}"
        );
    }
}
