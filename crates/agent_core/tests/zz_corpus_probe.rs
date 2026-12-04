//! Policy probe for the "ask more, block less" work: runs the corpus of developer tool calls (`fixtures/ask_corpus.txt`) through `decide` in
//! all five modes, with the production context, and writes one TSV line per call: `category, plan, ask, edit, automatic, bypass, call`
//! where each verdict is `A|Q|D|C:<rule>` (C = a refusal with a card).
//! Run: `INTELY_CORPUS_OUT=out.tsv cargo test -p intely-agent-core --test zz_corpus_probe -- --ignored` (INTELY_CORPUS overrides the corpus).
mod common;

#[test]
#[ignore]
fn corpus_probe() {
    let Ok(out_path) = std::env::var("INTELY_CORPUS_OUT") else { return };
    let w = common::corpus::world();
    let mut out = common::corpus::table(&w).join("\n");
    out.push('\n');
    std::fs::write(out_path, out).unwrap();
}
