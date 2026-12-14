//! Wire v1 peer for a single visualization.
fn main() -> std::io::Result<()> {
    fallow_viz::serve(std::io::stdin().lock(), std::io::stdout().lock())
}
