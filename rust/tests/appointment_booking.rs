// To run with the patient configured in APPOINTMENT_TEST_PATIENT (.env):
// RUN_NOSCURA_LOGIN_SMOKE=1 cargo test --test appointment_booking -- --test-threads=1
use noscura_e2e::support::appointments::{AppointmentMode, book_appointment};
use noscura_e2e::support::auth;
use noscura_e2e::support::config;
use playwright_rs::protocol::page::Page;
use playwright_rs::protocol::playwright::Playwright;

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

fn appointment_test_patient() -> anyhow::Result<String> {
    let name = config::appointment_test_patient()
        .ok_or_else(|| anyhow::anyhow!("Set APPOINTMENT_TEST_PATIENT to the patient name to use."))?;
    Ok(name)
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
    if let Some(script) = config::app_check_init_script() {
        context.add_init_script(&script).await?;
    }
    let page = context.new_page().await?;
    Ok((playwright, browser, page))
}

#[tokio::test]
async fn staff_can_search_a_patient_and_book_an_offline_appointment() -> anyhow::Result<()> {
    skip_or_continue!();
    let patient_name = appointment_test_patient()?;
    let (_playwright, browser, page) = new_page().await?;

    auth::login(&page).await?;
    book_appointment(&page, &patient_name, AppointmentMode::Offline).await?;

    browser.close().await?;
    Ok(())
}

#[tokio::test]
async fn staff_can_search_a_patient_and_book_an_online_appointment() -> anyhow::Result<()> {
    skip_or_continue!();
    let patient_name = appointment_test_patient()?;
    let (_playwright, browser, page) = new_page().await?;

    auth::login(&page).await?;
    book_appointment(&page, &patient_name, AppointmentMode::Online).await?;

    browser.close().await?;
    Ok(())
}
