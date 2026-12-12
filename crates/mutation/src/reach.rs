//! Entry probes and the outline of a source file.
//!
//! A dry run that selects test files by reach records which functions each
//! test file enters. The instrumented text then tells the runtime at the
//! start of the module and at the start of the body of each outer function,
//! with a probe id. The runtime records a probe id like a mutant hit.
//!
//! An outer function is a function that no other function contains: a
//! declaration, an expression, an arrow, a method, a getter, a setter or a
//! constructor. The body of a function is its block, or the expression of an
//! arrow. A function inside a body runs only after its outer function
//! entered, so the probe of the outer function covers it.
//!
//! The [`Outline`] of a text gives a hash of each outer function body and a
//! hash of the skeleton: the text with each outer function body replaced by
//! a marker. The skeleton holds the imports, the top-level statements, the
//! class field initializers, the static blocks, the decorators, and the name
//! and parameters of each function. Parameters are not in the body, because
//! code can read `fn.length` of a function that never runs. When the
//! skeleton and each body that a test file entered are equal to a recorded
//! outline, the test file runs the same code as in the recorded run, until it
//! enters a body that changed.

use oxc_ast::ast::{ArrowFunctionBody, ArrowFunctionExpression, Function, FunctionBody, Program};
use oxc_ast_visit::{Visit, walk};
use oxc_span::GetSpan;
use oxc_syntax::scope::ScopeFlags;
use xxhash_rust::xxh3::xxh3_64;

pub use crate::outline::{Outline, OutlineBody};

/// The prelude function that records the entry of a function body.
///
/// A body calls `__fallow_m_r(ordinal, key)` with the ordinal of its outer
/// function in source order and the [`probe_key`] of its path. The function
/// gives the runtime the probe id `r`, the key, a dot and the ordinal (see
/// [`function_probe`]). Mutant ids are hex digits, so a probe id never equals
/// one.
pub const PROBE_FUNCTION: &str = "__fallow_m_r";

/// The name prefix of the slot array of the prelude function.
const PROBE_SLOTS: &str = "__fallow_m_s_";

/// The slot array of the text with the probe key `key`. The name holds the
/// key, so two classic scripts never share one array.
pub fn probe_slots(key: &str) -> String {
    format!("{PROBE_SLOTS}{key}")
}

/// The name prefix of the prelude function that reports a body entry to the
/// runtime (see [`probe_prelude`]).
const PROBE_REPORT: &str = "__fallow_m_q_";

/// The name prefix of the prelude function that does nothing (see
/// [`probe_prelude`]).
const PROBE_SKIP: &str = "__fallow_m_n_";

/// The report function of the text with the probe key `key`. The name holds
/// the key, so the function of one classic script never replaces a global of
/// another script.
pub fn probe_report(key: &str) -> String {
    format!("{PROBE_REPORT}{key}")
}

/// The function that does nothing, of the text with the probe key `key`. The
/// name holds the key for the same reason as [`probe_report`].
pub fn probe_skip(key: &str) -> String {
    format!("{PROBE_SKIP}{key}")
}

/// The prelude part of the entry probes for a text with `bodies` outer
/// function bodies, and the module probe. It follows the other prelude
/// functions.
///
/// A hot function can enter its body millions of times in one test, and code
/// that runs cold pays for each call into the runtime. The runtime needs
/// each probe id only once for each set of hits that it reports. It counts
/// those sets in `g`, its epoch. The slot of a body keeps the epoch of its
/// last report, so the prelude calls the runtime once for each body and
/// epoch.
///
/// The probe function only reads values and then calls one of two
/// functions: [`probe_skip`] when the slot already holds the epoch, else
/// [`probe_report`] with the runtime that it read. The probe function has no
/// branch with a call or a store. V8 can inline the probe into a hot
/// function. A branch that calls or stores, and that ran one time, then
/// stays in the optimized code of the caller. In a hash loop that V8
/// optimized on stack replacement, such a branch made V8 allocate a heap
/// number in each iteration, and the loop ran 5 times slower (issue 6298).
///
/// The checks use truthiness, not a compare with `undefined`, because the
/// probed module can declare its own `undefined` binding.
///
/// A call with another key comes from a body that runs out of its own text:
/// a body whose source another module evaluates, or a body of another
/// classic script, which shares this global function. The report function
/// gives that probe id to the runtime with no slot.
///
/// The slot array is a `var` that the report function creates on its first
/// call. A function declaration and a `var` exist from the start of the
/// module, so a module cycle can call a probe before the prelude line runs.
///
/// Each call site holds the call text, and a probed file can hold thousands
/// of bodies. The text stays short, because each worker compiles it.
pub fn probe_prelude(key: &str, bodies: usize) -> String {
    let slots = probe_slots(key);
    let report = probe_report(key);
    let skip = probe_skip(key);
    let module = module_probe(key);
    format!(
        " var {slots};function {PROBE_FUNCTION}(i,k){{var m=globalThis.__fallowMutation,s={slots};(m&&k===\"{key}\"&&s&&s[i]===m.g?{skip}:{report})(i,k,m)}}function {skip}(){{}}function {report}(i,k,m){{var s;if(!m)return;if(k!==\"{key}\"){{if(typeof m.r===\"function\")m.r(\"r\"+k+\".\"+i);return}}s={slots}||({slots}=new Int32Array({bodies}));if(s[i]!==m.g){{s[i]=m.g;if(typeof m.r===\"function\")m.r(\"r{key}.\"+i)}}}}{{let m=globalThis.__fallowMutation;if(m&&typeof m.r===\"function\")m.r(\"{module}\")}}"
    )
}

/// The probe key of a root-relative path: 16 lowercase hex digits.
pub fn probe_key(path: &str) -> String {
    format!("{:016x}", xxh3_64(path.as_bytes()))
}

/// The probe id of the module of `key`.
pub fn module_probe(key: &str) -> String {
    format!("r{key}.m")
}

/// The probe id of the outer function `ordinal` of `key`.
pub fn function_probe(key: &str, ordinal: usize) -> String {
    format!("r{key}.{ordinal}")
}

/// Where the probe of a body goes.
#[derive(Debug, Clone, Copy)]
enum ProbeSite {
    /// A statement at `offset`, after the directive prologue of the block.
    /// `after_directive` asks for a `;` first, as a directive can end with
    /// no semicolon.
    Statement { offset: u32, after_directive: bool },
    /// A block that probes entry and returns the arrow's original expression.
    Expression,
}

#[derive(Debug, Clone, Copy)]
pub struct Body {
    /// The start of the function node: its parameters and its name start
    /// here or later.
    pub start: u32,
    /// The span of the body.
    pub span: (u32, u32),
    site: ProbeSite,
}

#[derive(Default)]
struct Collector {
    bodies: Vec<Body>,
    depth: u32,
}

impl Collector {
    fn block(&mut self, start: u32, body: &FunctionBody<'_>) {
        let site = match body.directives.last() {
            Some(directive) => ProbeSite::Statement {
                offset: directive.span.end,
                after_directive: true,
            },
            None => ProbeSite::Statement {
                offset: body.span.start + 1,
                after_directive: false,
            },
        };
        self.bodies.push(Body {
            start,
            span: (body.span.start, body.span.end),
            site,
        });
    }
}

impl<'a> Visit<'a> for Collector {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if self.depth == 0
            && let Some(body) = &it.body
        {
            self.block(it.span.start, body);
        }
        self.depth += 1;
        walk::walk_function(self, it, flags);
        self.depth -= 1;
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        if self.depth == 0 {
            match &it.body {
                ArrowFunctionBody::FunctionBody(body) => self.block(it.span.start, body),
                expression => {
                    let span = expression.span();
                    self.bodies.push(Body {
                        start: it.span.start,
                        span: (span.start, span.end),
                        site: ProbeSite::Expression,
                    });
                }
            }
        }
        self.depth += 1;
        walk::walk_arrow_function_expression(self, it);
        self.depth -= 1;
    }
}

pub fn collect(program: &Program<'_>) -> Vec<Body> {
    let mut collector = Collector::default();
    collector.visit_program(program);
    let mut bodies = collector.bodies;
    bodies.sort_by_key(|body| body.span.0);
    bodies
}

/// The outline of the parsed `program` of `source`.
pub fn outline_of(program: &Program<'_>, source: &str) -> Outline {
    crate::outline::outline(program, source, &collect(program))
}

/// One probe text for the emitter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub offset: u32,
    pub text: String,
    /// For the closing brace of an arrow body: the index of the probe
    /// that opens it. The emitter writes both in the same branch.
    pub opener: Option<usize>,
}

/// The call of the probe of the body `ordinal`. A function that code moves
/// out of its module (for example by `toString` and `eval`) can run where no
/// prelude function exists, so the call checks for it first.
fn guarded_call(key: &str, ordinal: usize) -> String {
    format!("typeof {PROBE_FUNCTION}==\"function\"&&{PROBE_FUNCTION}({ordinal},\"{key}\")")
}

/// The probes of the outer function bodies of `program`, sorted by offset,
/// and the outline.
pub fn probes(program: &Program<'_>, source: &str, key: &str) -> (Vec<Probe>, Outline) {
    let bodies = collect(program);
    let mut probes = Vec::with_capacity(bodies.len() + 1);
    for (ordinal, body) in bodies.iter().enumerate() {
        let call = guarded_call(key, ordinal);
        match body.site {
            ProbeSite::Statement {
                offset,
                after_directive,
            } => probes.push(Probe {
                offset,
                text: if after_directive {
                    format!(";{call};")
                } else {
                    format!("{call};")
                },
                opener: None,
            }),
            ProbeSite::Expression => {
                let opener = probes.len();
                probes.push(Probe {
                    offset: body.span.0,
                    text: format!("{{{call}; return "),
                    opener: None,
                });
                probes.push(Probe {
                    offset: body.span.1,
                    text: ";}".to_owned(),
                    opener: Some(opener),
                });
            }
        }
    }
    // Outer bodies never nest, so a stable sort by offset keeps the end of
    // one arrow before the start of a body at the same offset.
    let order: Vec<usize> = {
        let mut order: Vec<usize> = (0..probes.len()).collect();
        order.sort_by_key(|&index| (probes[index].offset, probes[index].opener.is_none()));
        order
    };
    let mut position = vec![0; probes.len()];
    for (new, &old) in order.iter().enumerate() {
        position[old] = new;
    }
    let sorted = order
        .iter()
        .map(|&old| {
            let probe = &probes[old];
            Probe {
                offset: probe.offset,
                text: probe.text.clone(),
                opener: probe.opener.map(|opener| position[opener]),
            }
        })
        .collect();
    (sorted, crate::outline::outline(program, source, &bodies))
}
