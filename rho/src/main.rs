//! The `rho` binary.

// glibc malloc tends to keep memory freed after large allocations (whole
// histories as JSON) spread over many threads; mimalloc returns it.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    rho::run(rho::Options {
        extensions: rho::features::extensions(),
        ..Default::default()
    })
    .await
}
