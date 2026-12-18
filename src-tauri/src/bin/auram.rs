#[tokio::main]
async fn main() -> std::process::ExitCode {
    auram_core::java_bridge::entry();
    auram_core::bench::cli::main(auram_core::bench::Account::Launcher).await
}
