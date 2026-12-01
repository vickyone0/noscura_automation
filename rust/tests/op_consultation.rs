
use playwright_rs::expect;
use noscura_e2e::support::auth;
use noscura_e2e::support::config;
use noscura_e2e::support::appointments::{book_appointment, select_available_time_slot, AppointmentMode};
use noscura_e2e::support::consultation::enter_appointment;
use noscura_e2e::support::new_patient::EXISTING_PATIENT_NAME;
use noscura_e2e::support::doctor_consultation::{create_and_use_case_template, CaseTemplateDraft};
use noscura_e2e::support::flutter::{
    all_text, bounding_box_when_stable, click_center, dropdown_near_label, first_matching,
    select_dropdown_option, text_below, text_matching,
    text_matching_within, type_into,
};
use playwright_rs::protocol::browser;
use playwright_rs::protocol::locator::{AriaRole, FilterOptions, GetByRoleOptions};
use playwright_rs::protocol::page::Page;
use playwright_rs::protocol::playwright::Playwright;
use regex::Regex;
use std::println;
use std::time::Duration;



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
    if let Some(script) = config::app_check_init_script() {
        context.add_init_script(&script).await?;
    }
    let page = context.new_page().await?;
    Ok((playwright, browser, page))
}

async fn click_visible_text(page: &Page, pattern: &Regex, timeout: Duration) -> anyhow::Result<()> {
    let target = text_matching_within(page, pattern, timeout).await?;
    let target_box = bounding_box_when_stable(&target).await?;
    let click_box: Vec<f64> = target
        .evaluate(
            r#"(el) => {
                const textRect = el.getBoundingClientRect();
                let best = textRect;
                for (let node = el; node && node.tagName === 'FLT-SEMANTICS'; node = node.parentElement) {
                    const rect = node.getBoundingClientRect();
                    if (rect.width > best.width && rect.height >= best.height) {
                        best = rect;
                    }
                    if (node.getAttribute('role') === 'button') {
                        best = rect;
                        break;
                    }
                }
                return [best.x, best.y, best.width, best.height];
            }"#,
            None::<()>,
        )
        .await
        .unwrap_or_else(|_| {
            vec![
                target_box.x,
                target_box.y,
                target_box.width,
                target_box.height,
            ]
        });

    println!(
        "Clicking text target at x={}, y={}, w={}, h={}",
        click_box[0], click_box[1], click_box[2], click_box[3]
    );
    page.mouse()
        .click(
            click_box[0] + click_box[2] / 2.0,
            click_box[1] + click_box[3] / 2.0,
            None,
        )
        .await?;
    Ok(())
}

async fn click_visible_text_if_present(
    page: &Page,
    pattern: &Regex,
    timeout: Duration,
) -> anyhow::Result<bool> {
    match click_visible_text(page, pattern, timeout).await {
        Ok(()) => Ok(true),
        Err(_) => Ok(false),
    }
}

async fn select_checkbox_near_label(page: &Page, label_pattern: &Regex) -> anyhow::Result<()> {
    let label = first_matching(&all_text(page), label_pattern)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Could not find checkbox label {label_pattern}."))?;
    let label_box = label
        .bounding_box()
        .await?
        .ok_or_else(|| anyhow::anyhow!("Could not read bounds for checkbox label {label_pattern}."))?;
    let checkboxes = page.locator("flt-semantics[role=\"checkbox\"]");
    let count = checkboxes.count().await?;
    let mut best: Option<(i32, f64)> = None;
    for i in 0..count as i32 {
        let Some(box_) = checkboxes.nth(i).bounding_box().await? else {
            continue;
        };
        let vertical_gap = (box_.y - label_box.y).abs();
        if vertical_gap > 40.0 {
            continue;
        }
        let horizontal_gap = (label_box.x - (box_.x + box_.width))
            .max(box_.x - (label_box.x + label_box.width))
            .max(0.0);
        let distance = vertical_gap + horizontal_gap;
        if best.map_or(true, |(_, best_distance)| distance < best_distance) {
            best = Some((i, distance));
        }
    }
    let (index, _) = best.ok_or_else(|| {
        anyhow::anyhow!("Could not find a checkbox beside label {label_pattern}.")
    })?;
    let checkbox = checkboxes.nth(index);
    click_center(page, &checkbox).await?;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        if checkbox.get_attribute("aria-checked").await?.as_deref() == Some("true") {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            anyhow::bail!("Checkbox {label_pattern} did not become checked after clicking.");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn select_radio_option(page: &Page, option_label: &str) -> anyhow::Result<()> {
    let option_group = page.locator(&format!(
        "flt-semantics[role=\"group\"][aria-label=\"{option_label}\"]"
    ));
    let radio = option_group.locator("flt-semantics[role=\"radio\"]").first();
    radio.wait_for(None).await.map_err(|_| {
        anyhow::anyhow!("Could not find the {option_label} receipt preference radio option.")
    })?;
    click_center(page, &radio).await?;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        if radio.get_attribute("aria-checked").await?.as_deref() == Some("true") {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            anyhow::bail!("Receipt preference {option_label} did not become selected.");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn insert_new_slot(page: &Page) -> anyhow::Result<()> {
    let before_insert_click = page.screenshot(None).await?;
    click_visible_text(
        page,
        &Regex::new(r"(?i)insert\s+a\s+slot")?,
        Duration::from_secs(45),
    )
    .await?;
    println!("Clicked Insert A Slot");

    tokio::time::sleep(Duration::from_secs(1)).await;
    let after_insert_click = page.screenshot(None).await?;
    let _ = std::fs::write(
        "/tmp/slot-manager-after-insert-slot-click.png",
        &after_insert_click,
    );

    if before_insert_click == after_insert_click {
        return Err(anyhow::anyhow!(
            "Insert A Slot was found, but clicking it did not visibly change the page. Wrote /tmp/slot-manager-after-insert-slot-click.png for debugging."
        ));
    }

    if !click_visible_text_if_present(
        page,
        &Regex::new(r"(?i)^Select Time$|^Time$|select\s+time")?,
        Duration::from_secs(5),
    )
    .await?
    {
        page.mouse().click(1000.0, 482.0, None).await?;
    }
    println!("Opened slot time picker");

    tokio::time::sleep(Duration::from_millis(500)).await;

    // Pick 3:00 in the Flutter time picker. These are viewport coordinates from the
    // app's own fixed-position modal in the default 1280x720 test window.
    page.mouse().click(1074.0, 413.0, None).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    page.mouse().click(990.0, 330.0, None).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;

    if !click_visible_text_if_present(
        page,
        &Regex::new(r"(?i)^OK$|^Done$|^Confirm$")?,
        Duration::from_secs(3),
    )
    .await?
    {
        page.mouse().click(1074.0, 563.0, None).await?;
    }
    println!("Selected slot time");

    tokio::time::sleep(Duration::from_secs(1)).await;
    let before_save = page.screenshot(None).await?;

    let saved = click_visible_text_if_present(
        page,
        &Regex::new(r"(?i)^Save$|^Submit$|^Add$|^Insert$|^Create$|^Create/Update Slots$")?,
        Duration::from_secs(8),
    )
    .await?;
    if !saved {
        let _ = std::fs::write(
            "/tmp/slot-manager-before-missing-save-button.png",
            &before_save,
        );
        return Err(anyhow::anyhow!(
            "Could not find the save/add button after selecting slot time. Wrote /tmp/slot-manager-before-missing-save-button.png for debugging."
        ));
    }
    println!("Submitted new slot");

    tokio::time::sleep(Duration::from_secs(2)).await;
    let after_save = page.screenshot(None).await?;
    let _ = std::fs::write("/tmp/slot-manager-after-new-slot-save.png", &after_save);
    if before_save == after_save {
        return Err(anyhow::anyhow!(
            "Slot submit did not visibly change the page. Wrote /tmp/slot-manager-after-new-slot-save.png for debugging."
        ));
    }

    Ok(())
}

// #[tokio::test]
// async fn edit_appointment_price() -> anyhow::Result<()>{

//     skip_or_continue!();

//     // Launch browser
//     let (_playwright, _browser, page) = new_page().await?;

//     // Login
//     auth::login(&page).await?;

//     println!("Login successful");

//     Ok(());
// }

#[tokio::test]
async fn slot_manager_smoke_test() -> anyhow::Result<()> {
    skip_or_continue!();

    // Launch browser
    let (_playwright, _browser, page) = new_page().await?;

    // Login
    auth::login(&page).await?;

    println!("Login successful");

    // Open Slot Manager
    let slot_manager_url = "https://admin-test.noscura.net/adminSlotManagerHostCopy?selectedPage=6&doctor=5XdRHykB9FS6D2aLc2dh";

    page.goto(slot_manager_url, None).await?;

    println!("Opened Slot Manager");
    println!("Current URL: {}", page.url());

    noscura_e2e::support::flutter::enable_flutter_accessibility(&page).await?;

    insert_new_slot(&page).await?;
    println!("Inserted a new slot");

    Ok(())
}

#[tokio::test]
async fn doctor_can_create_and_use_a_case_template() -> anyhow::Result<()> {
    skip_or_continue!();

    let (_playwright, browser, page) = new_page().await?;

    auth::login(&page).await?;
    println!("Login successful");

    // let case_template_url = "https://admin-test.noscura.net/templatesAvailableCopy?config=CA18ll7iNG1bE3HeLC6a&selected=7&doctor=5XdRHykB9FS6D2aLc2dh";
    // page.goto(case_template_url, None).await?;
    // println!("Opened Case Template page");
    // println!("Current URL: {}", page.url());

    let button = page.locator("role=button[name=\"Outpatient\"]");
    button.wait_for(None).await?; // waits for it to attach + become visible
    button.click(None).await?;

    let button = page.locator("role=button[name=\"Template Manager\"]");
    button.wait_for(None).await?; // waits for it to attach + become visible
    button.click(None).await?;

    let button = page.locator("role=button[name=\"Create Template\"]");
    button.wait_for(None).await?; // waits for it to attach + become visible
    button.click(None).await?;

    let field = page.locator("input[aria-label=\"e.g., : heart checkup\"]");
    field.fill("Heart Checkup Template", None).await?;

    // Give the overlay a moment to paint, then dump what appeared
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let clicked: bool = page
        .evaluate(
            "() => {
        const candidates = [...document.querySelectorAll('flt-semantics[role=button]')]
            .filter(el => el.textContent.trim() === 'Please select...');
        const target = candidates[0];
        if (!target) return false;
        target.click();
        return true;
    }",
            None::<&()>,
        )
        .await?;

    if !clicked {
        panic!("dropdown trigger not found");
    }

    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let candidates: String = page
        .evaluate(
            "() => JSON.stringify([...document.querySelectorAll('flt-semantics[role=button]')]
        .filter(el => el.textContent.trim() === 'Please select...')
        .map(el => ({
            id: el.id,
            width: el.style.width,
            text: el.textContent.trim()
        })))",
            None::<&()>,
        )
        .await?;
    println!("remaining 'Please select...' dropdowns: {candidates}");

    // let option = page.locator("text=General Medicine"); // swap in the real option label
    // option.click(None).await?;

    // let button = page.locator("flt-semantics[role=button][style*='width: 40px'][style*='height: 40px']");
    // button.first().click(None).await?;

    println!("Opened create Case Template page");

    // let suffix = std::time::SystemTime::now()
    //     .duration_since(std::time::UNIX_EPOCH)?
    //     .as_secs();
    // let draft = CaseTemplateDraft::new(
    //     format!("Automation Case Template {suffix}"),
    //     format!("Automation case template content {suffix}"),
    // );

    // if let Err(e) = create_and_use_case_template(&page, &draft).await {
    //     let bytes = page.screenshot(None).await?;
    //     std::fs::write("/tmp/case-template-debug.png", bytes)?;
    //     eprintln!("create_and_use_case_template failed: {e}");
    //     return Err(e);
    // }

    // browser.close().await?;
    Ok(())
}

#[tokio::test]
async fn tc_op_001_open_op_dashboard() -> anyhow::Result<()> {
    skip_or_continue!();

    let (_playwright, browser, page) = new_page().await?;
    auth::login(&page).await?;

    let outpatient = page.locator("role=button[name=\"Outpatient\"]");
    outpatient.wait_for(None).await?;
    outpatient.click(None).await?;

    text_matching_within(
        &page,
        &Regex::new(r"(?i)^Today’s Tasks$")?,
        Duration::from_secs(10),
    )
    .await?;

    browser.close().await?;
    Ok(())
}

#[tokio::test]
async fn tc_op_002_search_patient_by_name() -> anyhow::Result<()> {
    skip_or_continue!();

    let (_playwright, browser, page) = new_page().await?;
    auth::login(&page).await?;

    let outpatient = page.locator("role=button[name=\"Outpatient\"]");
    outpatient.wait_for(None).await?;
    outpatient.click(None).await?;

    let search_box = page
        .get_by_role(
            AriaRole::Textbox,
            Some(
                GetByRoleOptions::default()
                    .name("Enter the patient's name or phone number")
                    .exact(false),
            ),
        )
        .first();
    search_box.wait_for(None).await?;
    type_into(&page, &search_box, "Brad Pitt").await?;

    // Flutter changes the search field's semantics after typing, so anchor the result check
    // to the stable Patient Search label. This excludes the same name in the task list.
    let patient_search_label = text_matching_within(
        &page,
        &Regex::new(r"(?i)^Patient Search$")?,
        Duration::from_secs(10),
    )
    .await?;
    let name_pattern = Regex::new(r"(?i)^Brad Pitt$")?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        match text_below(&page, &patient_search_label, &name_pattern, 160.0).await {
            Ok(_) => break,
            Err(error) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(300)).await;
                let _ = error;
            }
            Err(error) => return Err(error),
        }
    }

    browser.close().await?;
    Ok(())
}

#[tokio::test]
async fn tc_op_004_proceed_from_patient_search_result() -> anyhow::Result<()> {

    skip_or_continue!();

    let (_playwright, browser, page) = new_page().await?;
    auth::login(&page).await?;

    let outpatient = page.locator("role=button[name=\"Outpatient\"]");
    outpatient.wait_for(None).await?;
    outpatient.click(None).await?;

    let search_box = page
        .get_by_role(
            AriaRole::Textbox,
            Some(
                GetByRoleOptions::default()
                    .name("Enter the patient's name or phone number")
                    .exact(false),
            ),
        )
        .first();
    search_box.wait_for(None).await?;
    type_into(&page, &search_box, "Brad Pitt").await?;




    let proceed = page.locator("role=button[name=\"Proceed\"]");
    proceed.wait_for(None).await?;
    proceed.click(None).await?;


     text_matching_within(
        &page,
        &Regex::new(r"(?i)^Schedule a consultation with our healthcare professionals$")?,
        Duration::from_secs(10),
    )
    .await?;



    Ok(())

}

#[tokio::test]
async fn tc_op_005_appointment_mode_options() -> anyhow::Result<()> {
    skip_or_continue!();

    for mode in ["Online", "Offline", "Homevisit"] {
        let (_playwright, browser, page) = new_page().await?;
        auth::login(&page).await?;

        let outpatient = page.locator("role=button[name=\"Outpatient\"]");
        outpatient.wait_for(None).await?;
        outpatient.click(None).await?;

        let search_box = page
            .get_by_role(
                AriaRole::Textbox,
                Some(
                    GetByRoleOptions::default()
                        .name("Enter the patient's name or phone number")
                        .exact(false),
                ),
            )
            .first();
        search_box.wait_for(None).await?;
        type_into(&page, &search_box, "Brad Pitt").await?;

        let proceed = page.locator("role=button[name=\"Proceed\"]");
        proceed.wait_for(None).await?;
        proceed.click(None).await?;

        let offline_mode = first_matching(
            &page.get_by_role(AriaRole::Button, None),
            &Regex::new(r"(?i)^Offline$")?,
        )
        .await?
        .ok_or_else(|| anyhow::anyhow!("Could not find the current Offline appointment mode."))?;
        click_center(&page, &offline_mode).await?;

        for option in ["Online", "Offline", "Homevisit"] {
            let option_pattern = format!(r"(?i)^{}$", regex::escape(option));
            let option_button = first_matching(
                &page.get_by_role(AriaRole::Button, None),
                &Regex::new(&option_pattern)?,
            )
            .await?
            .ok_or_else(|| anyhow::anyhow!("Appointment mode option {option} did not appear."))?;
            if !option_button.is_visible().await.unwrap_or(false) {
                anyhow::bail!("Appointment mode option {option} is not visible.");
            }
        }

        let mode_pattern = format!(r"(?i)^{}$", regex::escape(mode));
        let selected_mode = first_matching(
            &page.get_by_role(AriaRole::Button, None),
            &Regex::new(&mode_pattern)?,
        )
        .await?
        .ok_or_else(|| anyhow::anyhow!("Appointment mode option {mode} did not appear."))?;
        click_center(&page, &selected_mode).await?;

        let selected_mode = page.locator(&format!(
            "flt-semantics[role=\"group\"][aria-label=\"{mode}\"]"
        ));
        selected_mode.wait_for(None).await.map_err(|_| {
            anyhow::anyhow!(
                "Appointment mode {mode} was clicked, but the selected mode control did not update."
            )
        })?;
        if !selected_mode.is_visible().await.unwrap_or(false) {
            anyhow::bail!("Selected appointment mode {mode} is not visible.");
        }

        browser.close().await?;
    }

    Ok(())
}

#[tokio::test]
async fn tc_op_006_required_fields_for_online_appointment() -> anyhow::Result<()>{

    skip_or_continue!();

   
        let (_playwright, browser, page) = new_page().await?;
        auth::login(&page).await?;

        let outpatient = page.locator("role=button[name=\"Outpatient\"]");
        outpatient.wait_for(None).await?;
        outpatient.click(None).await?;

        let search_box = page
            .get_by_role(
                AriaRole::Textbox,
                Some(
                    GetByRoleOptions::default()
                        .name("Enter the patient's name or phone number")
                        .exact(false),
                ),
            )
            .first();
        search_box.wait_for(None).await?;
        type_into(&page, &search_box, "Brad Pitt").await?;

        let proceed = page.locator("role=button[name=\"Proceed\"]");
        proceed.wait_for(None).await?;
        proceed.click(None).await?;

        let current_mode = first_matching(
            &page.get_by_role(AriaRole::Button, None),
            &Regex::new(r"(?i)^Offline$")?,
        )
        .await?
        .ok_or_else(|| anyhow::anyhow!("Could not find the current appointment mode."))?;
        click_center(&page, &current_mode).await?;
        let online_option = first_matching(
            &page.get_by_role(AriaRole::Button, None),
            &Regex::new(r"(?i)^Online$")?,
        )
        .await?
        .ok_or_else(|| anyhow::anyhow!("Online appointment mode option did not appear."))?;
        click_center(&page, &online_option).await?;

        let centre_dropdown = dropdown_near_label(&page, &Regex::new(r"(?i)^Centre\*?$")?).await?;
        select_dropdown_option(
            &page,
            &centre_dropdown,
            &Regex::new(r"(?i)^Narayana hospital$")?,
        )
        .await?;
        text_matching(&page, &Regex::new(r"(?i)^Narayana hospital$")?).await?;

        let department_dropdown =
            dropdown_near_label(&page, &Regex::new(r"(?i)^Department\*?$")?).await?;
        select_dropdown_option(
            &page,
            &department_dropdown,
            &Regex::new(r"(?i)^General Medicine$")?,
        )
        .await?;
        text_matching(&page, &Regex::new(r"(?i)^General Medicine$")?).await?;

        let doctor_dropdown = dropdown_near_label(&page, &Regex::new(r"(?i)^Doctor\*?$")?).await?;
        select_dropdown_option(
            &page,
            &doctor_dropdown,
            &Regex::new(r"(?i)^Kishan D$")?,
        )
        .await?;
        text_matching(&page, &Regex::new(r"(?i)^Kishan D$")?).await?;

        Ok(())
  

}

#[tokio::test]
async fn tc_op_008_select_an_available_appointment_time() -> anyhow::Result<()> {


    skip_or_continue!();

   
        let (_playwright, browser, page) = new_page().await?;
        auth::login(&page).await?;

        let outpatient = page.locator("role=button[name=\"Outpatient\"]");
        outpatient.wait_for(None).await?;
        outpatient.click(None).await?;

        let search_box = page
            .get_by_role(
                AriaRole::Textbox,
                Some(
                    GetByRoleOptions::default()
                        .name("Enter the patient's name or phone number")
                        .exact(false),
                ),
            )
            .first();
        search_box.wait_for(None).await?;
        type_into(&page, &search_box, "Brad Pitt").await?;

        let proceed = page.locator("role=button[name=\"Proceed\"]");
        proceed.wait_for(None).await?;
        proceed.click(None).await?;

        let current_mode = first_matching(
            &page.get_by_role(AriaRole::Button, None),
            &Regex::new(r"(?i)^Offline$")?,
        )
        .await?
        .ok_or_else(|| anyhow::anyhow!("Could not find the current appointment mode."))?;
        click_center(&page, &current_mode).await?;
        let online_option = first_matching(
            &page.get_by_role(AriaRole::Button, None),
            &Regex::new(r"(?i)^Online$")?,
        )
        .await?
        .ok_or_else(|| anyhow::anyhow!("Online appointment mode option did not appear."))?;
        click_center(&page, &online_option).await?;

        let centre_dropdown =
            dropdown_near_label(&page, &Regex::new(r"(?i)^Centre\*?$")?).await?;
        select_dropdown_option(
            &page,
            &centre_dropdown,
            &Regex::new(r"(?i)^Narayana hospital$")?,
        )
        .await?;
        let department_dropdown =
            dropdown_near_label(&page, &Regex::new(r"(?i)^Department\*?$")?).await?;
        select_dropdown_option(
            &page,
            &department_dropdown,
            &Regex::new(r"(?i)^General Medicine$")?,
        )
        .await?;
        let doctor_dropdown = dropdown_near_label(&page, &Regex::new(r"(?i)^Doctor\*?$")?).await?;
        select_dropdown_option(
            &page,
            &doctor_dropdown,
            &Regex::new(r"(?i)^Kishan D$")?,
        )
        .await?;

        let booking_dialog = page
            .get_by_role(AriaRole::Dialog, None)
            .filter(FilterOptions::default().has_text("Book Appointments"));
        let (date_label, slot_label) =
            select_available_time_slot(&page, &booking_dialog, AppointmentMode::Online).await?;

        let booking_details = page
            .get_by_role(AriaRole::Dialog, None)
            .filter(FilterOptions::default().has_text("Booking Confirmation"));
        booking_details.wait_for(None).await?;
        let details_text = booking_details.inner_text().await?;
        if !details_text.contains(&date_label) {
            anyhow::bail!(
                "Booking confirmation did not show the selected date '{date_label}': {details_text}"
            );
        }

    Ok(())

}

#[tokio::test]
async fn tc_op_009_booking_confirmation_payment_options() -> anyhow::Result<()>{


     skip_or_continue!();

   
        let (_playwright, browser, page) = new_page().await?;
        auth::login(&page).await?;

        let outpatient = page.locator("role=button[name=\"Outpatient\"]");
        outpatient.wait_for(None).await?;
        outpatient.click(None).await?;

        let search_box = page
            .get_by_role(
                AriaRole::Textbox,
                Some(
                    GetByRoleOptions::default()
                        .name("Enter the patient's name or phone number")
                        .exact(false),
                ),
            )
            .first();
        search_box.wait_for(None).await?;
        type_into(&page, &search_box, "Brad Pitt").await?;

        let proceed = page.locator("role=button[name=\"Proceed\"]");
        proceed.wait_for(None).await?;
        proceed.click(None).await?;

        let current_mode = first_matching(
            &page.get_by_role(AriaRole::Button, None),
            &Regex::new(r"(?i)^Offline$")?,
        )
        .await?
        .ok_or_else(|| anyhow::anyhow!("Could not find the current appointment mode."))?;
        click_center(&page, &current_mode).await?;
        let online_option = first_matching(
            &page.get_by_role(AriaRole::Button, None),
            &Regex::new(r"(?i)^Online$")?,
        )
        .await?
        .ok_or_else(|| anyhow::anyhow!("Online appointment mode option did not appear."))?;
        click_center(&page, &online_option).await?;


        let booking_dialog = page
            .get_by_role(AriaRole::Dialog, None)
            .filter(FilterOptions::default().has_text("Book Appointments"));
        let (date_label, slot_label) =
            select_available_time_slot(&page, &booking_dialog, AppointmentMode::Online).await?;

        let booking_details = page
            .get_by_role(AriaRole::Dialog, None)
            .filter(FilterOptions::default().has_text("Booking Confirmation"));
        booking_details.wait_for(None).await?;

        let details_text = booking_details.inner_text().await?;
        if !details_text.contains(&date_label) {
            anyhow::bail!("Booking confirmation is missing selected date '{date_label}': {details_text}");
        }
        // Flutter exposes the separator before AM/PM as a narrow nonbreaking space.
        let normalized_details = details_text.split_whitespace().collect::<Vec<_>>().join(" ");
        let normalized_slot = slot_label.split_whitespace().collect::<Vec<_>>().join(" ");
        if !normalized_details.contains(&normalized_slot) {
            anyhow::bail!("Booking confirmation is missing selected time '{slot_label}': {details_text}");
        }
        if !Regex::new(r"(?i)consultation\s+fees?")?.is_match(&details_text) {
            anyhow::bail!("Booking confirmation is missing the Consultation Fees label: {details_text}");
        }
        if !Regex::new(r"(?i)rs\.?|₹")?.is_match(&details_text) {
            anyhow::bail!("Booking confirmation is missing the fee currency: {details_text}");
        }

        select_checkbox_near_label(&page, &Regex::new(r"(?i)^UPI$")?).await?;
        select_checkbox_near_label(&page, &Regex::new(r"(?i)^Wallet$")?).await?;
        select_checkbox_near_label(&page, &Regex::new(r"(?i)^Cash")?).await?;

        //select_checkbox_near_label(&page, &Regex::new(r"(?i)^Pay Later$")?).await?;
        select_radio_option(&page, "Yes").await?;
        select_radio_option(&page, "No").await?;

    Ok(())
}

#[tokio::test]
async fn tc_op_011_confirm_appointment_booking() -> anyhow::Result<()>{


    skip_or_continue!();

   
        let (_playwright, browser, page) = new_page().await?;
        auth::login(&page).await?;

        let outpatient = page
        .get_by_role(
            AriaRole::Button,
            Some(GetByRoleOptions::default().name("Outpatient").exact(false)),
        )
        .first();
        expect(outpatient.clone())
        .with_timeout(Duration::from_secs(15))
        .to_be_visible()
        .await?;
        outpatient.click(None).await?;

        let search_box = page
            .get_by_role(
                AriaRole::Textbox,
                Some(
                    GetByRoleOptions::default()
                        .name("Enter the patient's name or phone number")
                        .exact(false),
                ),
            )
            .first();
        search_box.wait_for(None).await?;
        type_into(&page, &search_box, "Brad Pitt").await?;

        let proceed = page.locator("role=button[name=\"Proceed\"]");
        proceed.wait_for(None).await?;
        proceed.click(None).await?;

        let current_mode = first_matching(
            &page.get_by_role(AriaRole::Button, None),
            &Regex::new(r"(?i)^Offline$")?,
        )
        .await?
        .ok_or_else(|| anyhow::anyhow!("Could not find the current appointment mode."))?;
        click_center(&page, &current_mode).await?;
        let online_option = first_matching(
            &page.get_by_role(AriaRole::Button, None),
            &Regex::new(r"(?i)^Online$")?,
        )
        .await?
        .ok_or_else(|| anyhow::anyhow!("Online appointment mode option did not appear."))?;
        click_center(&page, &online_option).await?;


        let booking_dialog = page
            .get_by_role(AriaRole::Dialog, None)
            .filter(FilterOptions::default().has_text("Book Appointments"));
        let (date_label, slot_label) =
            select_available_time_slot(&page, &booking_dialog, AppointmentMode::Online).await?;

        let booking_details = page
            .get_by_role(AriaRole::Dialog, None)
            .filter(FilterOptions::default().has_text("Booking Confirmation"));
        booking_details.wait_for(None).await?;

        let details_text = booking_details.inner_text().await?;
        if !details_text.contains(&date_label) {
            anyhow::bail!("Booking confirmation is missing selected date '{date_label}': {details_text}");
        }
        let normalized_details = details_text.split_whitespace().collect::<Vec<_>>().join(" ");
        let normalized_slot = slot_label.split_whitespace().collect::<Vec<_>>().join(" ");
        if !normalized_details.contains(&normalized_slot) {
            anyhow::bail!("Booking confirmation is missing selected time '{slot_label}': {details_text}");
        }


        select_radio_option(&page, "No").await?;

    let confirm_button = page
        .get_by_role(
            AriaRole::Button,
            Some(
                GetByRoleOptions::default()
                    .name("Confirm Booking")
                    .exact(true),
            ),
        )
        .first();
    click_center(&page, &confirm_button).await?;


    tokio::time::sleep(Duration::from_secs(5)).await;

    for (description, value) in [("patient name", "Brad Pitt".to_string())] {
        let escaped_value = regex::escape(&value);
        let pattern = Regex::new(&format!("^{escaped_value}$"))?;
        println!("{:?}",pattern);
        
        let visible_detail = text_matching(&page, &pattern).await.map_err(|_| {
            anyhow::anyhow!("Outpatient page does not show the {description} '{value}' after booking.")
        })?;
        expect(visible_detail)
            .with_timeout(Duration::from_secs(5))
            .to_be_visible()
            .await?;
    }

    let appointment_pattern = Regex::new(&format!(
        r"{}\s*,?\s*{}",
        regex::escape(&date_label),
        regex::escape(&slot_label),
    ))?;
    println!("{:?}", appointment_pattern);
    let appointment_detail = text_matching(&page, &appointment_pattern)
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "Outpatient page does not show the appointment date and time '{date_label}, {slot_label}' after booking."
            )
        })?;
    expect(appointment_detail)
        .with_timeout(Duration::from_secs(5))
        .to_be_visible()
        .await?;


    Ok(())

}

#[tokio::test]
async fn tc_op_012_verify_patient_consultation_header() -> anyhow::Result<()>{
    
    skip_or_continue!();

   
        let (_playwright, browser, page) = new_page().await?;
        auth::login(&page).await?;

        let outpatient = page
        .get_by_role(
            AriaRole::Button,
            Some(GetByRoleOptions::default().name("Outpatient").exact(false)),
        )
        .first();
        expect(outpatient.clone())
        .with_timeout(Duration::from_secs(15))
        .to_be_visible()
        .await?;
        outpatient.click(None).await?;

        let search_box = page
            .get_by_role(
                AriaRole::Textbox,
                Some(
                    GetByRoleOptions::default()
                        .name("Enter the patient's name or phone number")
                        .exact(false),
                ),
            )
            .first();
        search_box.wait_for(None).await?;
        type_into(&page, &search_box, "Brad Pitt").await?;

        let proceed = page.locator("role=button[name=\"Proceed\"]");
        proceed.wait_for(None).await?;
        proceed.click(None).await?;

        let booking_dialog = page
            .get_by_role(AriaRole::Dialog, None)
            .filter(FilterOptions::default().has_text("Book Appointments"));
        let mode_dropdown =
            dropdown_near_label(&page, &Regex::new(r"(?i)^Appointment Mode\*?$")?).await?;
        select_dropdown_option(&page, &mode_dropdown, &Regex::new(r"(?i)^Online$")?).await?;

        let (date_label, slot_label) =
            select_available_time_slot(&page, &booking_dialog, AppointmentMode::Online).await?;

        let booking_details = page
            .get_by_role(AriaRole::Dialog, None)
            .filter(FilterOptions::default().has_text("Booking Confirmation"));
        booking_details.wait_for(None).await?;

        let details_text = booking_details.inner_text().await?;
        if !details_text.contains(&date_label) {
            anyhow::bail!("Booking confirmation is missing selected date '{date_label}': {details_text}");
        }
        let normalized_details = details_text.split_whitespace().collect::<Vec<_>>().join(" ");
        let normalized_slot = slot_label.split_whitespace().collect::<Vec<_>>().join(" ");
        if !normalized_details.contains(&normalized_slot) {
            anyhow::bail!("Booking confirmation is missing selected time '{slot_label}': {details_text}");
        }


        select_radio_option(&page, "No").await?;

    let confirm_button = page
        .get_by_role(
            AriaRole::Button,
            Some(
                GetByRoleOptions::default()
                    .name("Confirm Booking")
                    .exact(true),
            ),
        )
        .first();
    click_center(&page, &confirm_button).await?;


    tokio::time::sleep(Duration::from_secs(5)).await;

    
    Ok(())
}
