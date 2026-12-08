#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    playwright_rs::install_browsers(Some(&["chromium"])).await?;
    Ok(())
}
