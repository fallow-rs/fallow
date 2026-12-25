#[test]
fn the_reason_texts_follow_the_order_of_the_report() {
    let codes: Vec<&str> = super::KEPT_REASON_TEXTS
        .iter()
        .map(|(code, _)| *code)
        .collect();
    assert_eq!(codes, fallow_output::MUTATION_KEEP_REASONS);
}
