use noscura_e2e::support::appointments::{AppointmentMode, book_appointment};
use noscura_e2e::support::auth;
use noscura_e2e::support::config;
use noscura_e2e::support::consultation::{
    add_imaging_test, add_investigation, add_medicine, enter_appointment,
    save_and_finish_appointment,
};
use noscura_e2e::support::flutter::text_matching;
use noscura_e2e::support::new_patient::EXISTING_PATIENT_NAME;
use playwright_rs::expect;
use playwright_rs::protocol::page::Page;
use playwright_rs::protocol::playwright::Playwright;
use regex::Regex;


fn skip_reason() -> Option<&'static str> {
    if !config::run_login_smoke() {
        return Some(
            "Set RUN_NOSCURA_LOGIN_SMOKE=1 to run the external Noscura admin login smoke test.",
        );
    }
    if config::login_email().is_none() {
        return Some("Set LOGIN_EMAIL before running this test.");
    }
    if config::login_password().is_none() {
        return Some("Set LOGIN_PASSWORD before running this test.");
    }
    None
}


macro_rules! skip_or_continue {
    () => {
        if let Some(reason) = skip_reason() {
            eprintln!("Skipping: {reason}");
            return Ok(());
        }
    };
}

async fn new_page() -> anyhow::Result<(Playwright, playwright_rs::protocol::browser::Browser, Page)>
{
    let playwright = Playwright::launch().await?;
    let browser = playwright
        .chromium()
        .launch_with_options(noscura_e2e::support::config::launch_options())
        .await?;
    let context = browser.new_context().await?;
    let page = context.new_page().await?;
    Ok((playwright, browser, page))
}