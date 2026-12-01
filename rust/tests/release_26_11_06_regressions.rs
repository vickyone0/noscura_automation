//! Regression checks for the Noscura registration/profile issues observed in Release 26-11-06.
//!
//! Safety: these tests are opt-in. The registration phone test may create a synthetic patient
//! if the application still accepts the invalid phone. The profile persistence test edits only
//! the disposable QA profile whose URL and name are provided through environment variables.
//!
//! Configure LOGIN_EMAIL, LOGIN_PASSWORD, and (when required) FIREBASE_APPCHECK_DEBUG_TOKEN
//! in the environment or local .env. Never put credentials or App Check tokens in this file.
//!
//! Run the non-mutating required-field check:
//!   RUN_NOSCURA_RELEASE_REGRESSION_TESTS=1 cargo test --test release_26_11_06_regressions blank_registration -- --ignored --test-threads=1
//!
//! Run the registration phone regression (may create one fake patient if still broken):
//!   RUN_NOSCURA_RELEASE_REGRESSION_TESTS=1 RUN_NOSCURA_MUTATING_TESTS=1 cargo test --test release_26_11_06_regressions invalid_phone -- --ignored --test-threads=1
//!
//! Run Advanced persistence against a disposable QA profile only:
//!   RUN_NOSCURA_RELEASE_REGRESSION_TESTS=1 RUN_NOSCURA_MUTATING_TESTS=1 QA_PATIENT_NAME=QATestValidation QA_PATIENT_PROFILE_URL='<full QA profile URL>' cargo test --test release_26_11_06_regressions advanced_text -- --ignored --test-threads=1
//!
//! The profile URL must include the complete record-specific query string, but it is supplied
//! by environment variable and is never printed by this test.

use anyhow::{Context, Result, ensure};
use noscura_e2e::support::flutter::{
    click_center, enable_flutter_accessibility, text_matching, text_matching_any, type_into,
};
use noscura_e2e::support::new_patient::{
    Gender, NewPatientRequiredDetails, fill_required_new_patient_fields, goto_new_patient_form,
};
use noscura_e2e::support::{auth, config};
use playwright_rs::expect;
use playwright_rs::protocol::browser::Browser;
use playwright_rs::protocol::locator::{AriaRole, GetByRoleOptions, Locator};
use playwright_rs::protocol::page::Page;
use playwright_rs::protocol::playwright::Playwright;
use regex::Regex;
use std::time::Duration;

fn enabled() -> bool {
    std::env::var("RUN_NOSCURA_RELEASE_REGRESSION_TESTS").as_deref() == Ok("1")
}

fn mutating_enabled() -> bool {
    std::env::var("RUN_NOSCURA_MUTATING_TESTS").as_deref() == Ok("1")
}

fn credentials_available() -> bool {
    config::login_email().is_some() && config::login_password().is_some()
}

fn require_opt_in(mutation: bool) -> Result<()> {
    ensure!(
        enabled(),
        "Not executed: set RUN_NOSCURA_RELEASE_REGRESSION_TESTS=1."
    );
    ensure!(
        !mutation || mutating_enabled(),
        "Not executed: set RUN_NOSCURA_MUTATING_TESTS=1 for a test that can create or modify a QA record."
    );
    ensure!(
        credentials_available(),
        "Not executed: set LOGIN_EMAIL and LOGIN_PASSWORD in the environment or local .env."
    );
    Ok(())
}

async fn new_page() -> Result<(Playwright, Browser, Page)> {
    let playwright = Playwright::launch().await?;
    let browser = playwright
        .chromium()
        .launch_with_options(config::launch_options())
        .await?;
    let context = browser.new_context().await?;
    if let Some(script) = config::app_check_init_script() {
        context.add_init_script(&script).await?;
    }
    let page = context.new_page().await?;
    Ok((playwright, browser, page))
}

async fn login(page: &Page) -> Result<()> {
    auth::login(page).await?;
    Ok(())
}

async fn submit_button(page: &Page) -> Locator {
    page.get_by_role(
        AriaRole::Button,
        Some(GetByRoleOptions::default().name("Submit").exact(true)),
    )
}

async fn save_patient_button(page: &Page) -> Locator {
    page.get_by_role(
        AriaRole::Button,
        Some(GetByRoleOptions::default().name("Save Patient").exact(true)),
    )
}

async fn screenshot_on_failure(page: &Page, name: &str) {
    if let Ok(bytes) = page.screenshot(None).await {
        let dir = std::path::Path::new(".playwright-mcp");
        let _ = std::fs::create_dir_all(dir);
        let path = dir.join(format!("{name}.png"));
        if std::fs::write(&path, bytes).is_ok() {
            eprintln!("Saved failure screenshot: {}", path.display());
        }
    }
}

async fn capture_step<T>(page: &Page, name: &str, result: Result<T>) -> Result<T> {
    match result {
        Ok(value) => Ok(value),
        Err(error) => {
            screenshot_on_failure(page, name).await;
            Err(error.context(format!("QA step failed: {name}")))
        }
    }
}

/// Checks that a blank registration gives the user field-level guidance.
/// This is intentionally non-mutating and safe to run independently.
#[tokio::test]
#[ignore = "Live TEST environment check; explicitly run with --ignored and opt-in environment variables."]
async fn blank_registration_shows_required_field_errors() -> Result<()> {
    require_opt_in(false)?;

    let (_playwright, browser, page) = new_page().await?;
    login(&page).await?;
    goto_new_patient_form(&page).await?;

    click_center(&page, &submit_button(&page).await).await?;
    tokio::time::sleep(Duration::from_secs(2)).await;

    let name_error = page.get_by_text("Name is required", false);
    let required_error = page.get_by_text("Field is required", false);
    let name_visible = name_error.is_visible().await.unwrap_or(false);
    let required_visible = required_error.is_visible().await.unwrap_or(false);
    if !name_visible || !required_visible {
        screenshot_on_failure(&page, "release-26-11-06-blank-required-errors").await;
    }
    ensure!(
        name_visible,
        "Expected an inline 'Name is required' message after blank submit."
    );
    ensure!(
        required_visible,
        "Expected an inline 'Field is required' message after blank submit."
    );

    browser.close().await?;
    Ok(())
}

/// Regression for the observed acceptance of a five-digit phone number.
/// This can create a fake patient if the bug is still present, so it requires an explicit opt-in.
#[tokio::test]
#[ignore = "May create a synthetic patient if invalid phone validation is still broken."]
async fn invalid_phone_is_rejected_before_registration_succeeds() -> Result<()> {
    require_opt_in(true)?;
    ensure!(
        config::new_patient_url().contains("admin-test.noscura.net"),
        "Refusing a mutating test outside admin-test.noscura.net."
    );

    let (_playwright, browser, page) = new_page().await?;
    login(&page).await?;
    goto_new_patient_form(&page).await?;

    let timestamp = timestamp_suffix();
    let patient_name = format!("QATestInvalidPhone{}", letters_from(&timestamp));
    let email = format!("qa{timestamp}@example.com");
    let mut details = NewPatientRequiredDetails::new(patient_name.clone(), "AUTO", "12345");
    details.gender = Some(Gender::Male);
    details.age = Some("30".to_owned());
    fill_required_new_patient_fields(&page, &details).await?;

    let email_input = noscura_e2e::support::flutter::textbox_near_label(
        &page,
        &Regex::new(r"(?i)^Email Address\*?$").unwrap(),
    )
    .await?;
    type_into(&page, &email_input, &email).await?;
    click_center(&page, &submit_button(&page).await).await?;
    tokio::time::sleep(Duration::from_secs(5)).await;

    let form_still_open = page.url().contains("/addPatient");
    let phone_error = text_matching_any(
        &page,
        &[
            "invalid phone",
            "phone number is invalid",
            "enter a valid phone",
            "valid phone number",
            "invalid mobile",
            "mobile number is invalid",
        ],
        Duration::from_secs(3),
    )
    .await;
    let phone_error_visible = match phone_error {
        Ok(locator) => locator.is_visible().await.unwrap_or(false),
        Err(_) => false,
    };
    if !form_still_open || !phone_error_visible {
        screenshot_on_failure(&page, "release-26-11-06-invalid-phone").await;
    }
    ensure!(
        form_still_open && phone_error_visible,
        "Expected a phone-specific format error while remaining on the registration form. If the site accepted the value, the synthetic record may exist as {patient_name} ({email}); no appointment was booked."
    );

    browser.close().await?;
    Ok(())
}

/// Regression for Advanced text fields not loading after save/reopen.
/// Requires a disposable QA patient profile URL and name; the test changes only Preferred Language.
#[tokio::test]
#[ignore = "Edits the explicitly configured disposable QA patient profile."]
async fn advanced_text_value_persists_after_edit_profile_reopen() -> Result<()> {
    require_opt_in(true)?;

    let profile_url = std::env::var("QA_PATIENT_PROFILE_URL").context(
        "Set QA_PATIENT_PROFILE_URL to the full profile URL of a disposable QA patient.",
    )?;
    let patient_name = std::env::var("QA_PATIENT_NAME")
        .context("Set QA_PATIENT_NAME to confirm this is a QA-owned test record.")?;
    ensure!(
        patient_name.starts_with("QATest") || patient_name.starts_with("Automation"),
        "Refusing to edit profile because QA_PATIENT_NAME does not look like a synthetic QA record."
    );
    ensure!(
        profile_url.starts_with("https://admin-test.noscura.net/patientprofileAll?"),
        "Refusing a profile URL outside the Noscura TEST profile route."
    );

    let (_playwright, browser, page) = new_page().await?;
    capture_step(&page, "login-to-test-site", login(&page).await).await?;
    capture_step(
        &page,
        "navigate-to-configured-qa-profile",
        page.goto(&profile_url, None)
            .await
            .map_err(anyhow::Error::from),
    )
    .await?;
    capture_step(
        &page,
        "enable-profile-page-accessibility",
        enable_flutter_accessibility(&page).await,
    )
    .await?;
    let patient_heading = capture_step(
        &page,
        "verify-qa-patient-profile-loaded",
        text_matching(
            &page,
            &Regex::new(&format!("(?i)^{}$", regex::escape(&patient_name))).unwrap(),
        )
        .await,
    )
    .await?;
    capture_step(
        &page,
        "verify-qa-patient-profile-visible",
        expect(patient_heading)
            .to_be_visible()
            .await
            .map_err(anyhow::Error::from),
    )
    .await?;

    let edit = page.get_by_role(
        AriaRole::Button,
        Some(GetByRoleOptions::default().name("Edit Profile").exact(true)),
    );
    capture_step(&page, "open-edit-profile", click_center(&page, &edit).await).await?;
    let advanced_tab = page.get_by_role(
        AriaRole::Button,
        Some(
            GetByRoleOptions::default()
                .name("Advanced Information")
                .exact(true),
        ),
    );
    capture_step(
        &page,
        "advanced-tab-visible",
        expect(advanced_tab.clone())
            .to_be_visible()
            .await
            .map_err(anyhow::Error::from),
    )
    .await?;
    capture_step(
        &page,
        "open-advanced-tab-before-edit",
        click_center(&page, &advanced_tab).await,
    )
    .await?;

    let language = capture_step(
        &page,
        "find-preferred-language-field",
        noscura_e2e::support::flutter::textbox_near_label(
            &page,
            &Regex::new(r"(?i)^Preferred Language\*?$").unwrap(),
        )
        .await,
    )
    .await?;
    capture_step(
        &page,
        "enter-preferred-language-value",
        type_into(&page, &language, "QATestLanguage").await,
    )
    .await?;
    let save = save_patient_button(&page).await;
    capture_step(
        &page,
        "save-edited-profile",
        click_center(&page, &save).await,
    )
    .await?;
    tokio::time::sleep(Duration::from_secs(3)).await;

    let edit_again = page.get_by_role(
        AriaRole::Button,
        Some(GetByRoleOptions::default().name("Edit Profile").exact(true)),
    );
    capture_step(
        &page,
        "reopen-edit-profile",
        click_center(&page, &edit_again).await,
    )
    .await?;
    let advanced_again = page.get_by_role(
        AriaRole::Button,
        Some(
            GetByRoleOptions::default()
                .name("Advanced Information")
                .exact(true),
        ),
    );
    capture_step(
        &page,
        "open-advanced-tab-after-reopen",
        click_center(&page, &advanced_again).await,
    )
    .await?;
    let reloaded_language = capture_step(
        &page,
        "find-reloaded-preferred-language-field",
        noscura_e2e::support::flutter::textbox_near_label(
            &page,
            &Regex::new(r"(?i)^Preferred Language\*?$").unwrap(),
        )
        .await,
    )
    .await?;
    let actual = reloaded_language
        .input_value(None)
        .await
        .unwrap_or_default();
    if actual != "QATestLanguage" {
        screenshot_on_failure(&page, "release-26-11-06-advanced-persistence").await;
    }
    ensure!(
        actual == "QATestLanguage",
        "Preferred Language did not reload for QA record {patient_name}; observed value: {actual:?}."
    );

    browser.close().await?;
    Ok(())
}

fn timestamp_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().to_string())
        .unwrap_or_else(|_| "test".to_owned())
}

fn letters_from(seed: &str) -> String {
    let mut value = seed.bytes().fold(0_u64, |acc, byte| {
        acc.wrapping_mul(31).wrapping_add(u64::from(byte))
    });
    (0..8)
        .map(|_| {
            let letter = (b'a' + (value % 26) as u8) as char;
            value /= 26;
            letter
        })
        .collect()
}
