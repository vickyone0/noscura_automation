use crate::support::flutter::{
    button_matching, button_right_of, click_center, dropdown_near_label, first_matching,
    select_dropdown_option, select_first_dropdown_option, text_matching, text_matching_within,
    textbox_near_label, type_into, type_into_verified, wait_for_url_matching,
};
use crate::support::new_patient::EXISTING_PATIENT_NAME;
use anyhow::{Result, anyhow};
use playwright_rs::expect;
use playwright_rs::protocol::locator::{AriaRole, FilterOptions, GetByRoleOptions, Locator};
use playwright_rs::protocol::page::Page;
use regex::Regex;
use std::time::Duration;

enum AdmissionSearchDestination {
    AdmitForm,
    ExistingAdmission,
}

// Admitting a patient who already has an active admission sends the search result to that
// serviceDetailsIP admission instead of the admit form. Since this suite reuses a fixed patient,
// admit_patient handles that state by discharging the stale admission and reopening the form.

// The search result is one wide card; the only element inside it with its own accessible name
// is a small unlabeled chevron icon, but clicking that precise ~24x24 icon doesn't reliably
// register a click. The card's own outer area is a separate, much larger button covering the
// whole row, and clicking that navigates reliably -- so target the widest button that renders
// just below the search box rather than the icon inside it.
async fn open_admission_form_for_patient(
    page: &Page,
    patient_name: &str,
) -> Result<AdmissionSearchDestination> {
    let inpatient_tab = page
        .get_by_role(
            AriaRole::Button,
            Some(GetByRoleOptions::default().name("Inpatient").exact(true)),
        )
        .first();
    expect(inpatient_tab.clone())
        .with_timeout(Duration::from_secs(15))
        .to_be_visible()
        .await?;
    click_center(page, &inpatient_tab).await?;

    let search_box = page.get_by_role(AriaRole::Textbox, None).first();
    expect(search_box.clone())
        .with_timeout(Duration::from_secs(15))
        .to_be_visible()
        .await?;
    type_into_verified(page, &search_box, patient_name).await?;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let result_row: Locator = loop {
        let attempt: Result<Locator> = async {
            let search_box_box = search_box
                .bounding_box()
                .await?
                .ok_or_else(|| anyhow!("Search box is not ready yet."))?;

            let buttons = page.get_by_role(AriaRole::Button, None);
            let count = match tokio::time::timeout(Duration::from_secs(3), buttons.count()).await {
                Ok(r) => r?,
                Err(_) => return Err(anyhow!("Button count timed out.")),
            };
            let mut found: Option<i32> = None;
            for i in 0..count as i32 {
                // A still-rendering page can shift the DOM mid-scan, leaving a given index
                // pointing at a since-detached node -- give each read its own short timeout
                // and skip it on failure rather than risk one stale node wedging the scan
                // (confirmed live in a sibling module: an unprotected version of this exact
                // kind of loop hung indefinitely).
                let box_ = match tokio::time::timeout(
                    Duration::from_millis(800),
                    buttons.nth(i).bounding_box(),
                )
                .await
                {
                    Ok(Ok(Some(b))) => b,
                    _ => continue,
                };
                let vertical_gap = box_.y - (search_box_box.y + search_box_box.height);
                if vertical_gap > 0.0 && vertical_gap < 150.0 && box_.width > 500.0 {
                    found = Some(i);
                }
            }
            match found {
                Some(i) => Ok(buttons.nth(i)),
                None => Err(anyhow!("Search result row has not rendered yet.")),
            }
        }
        .await;

        match attempt {
            Ok(row) => break row,
            Err(e) => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(e);
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        }
    };

    click_center(page, &result_row).await?;
    let admit_patient_pattern = Regex::new(r"admitPatient").unwrap();
    let existing_admission_pattern = Regex::new(r"serviceDetailsIP").unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let url = page.url();
        if admit_patient_pattern.is_match(&url) {
            return Ok(AdmissionSearchDestination::AdmitForm);
        }
        if existing_admission_pattern.is_match(&url) {
            return Ok(AdmissionSearchDestination::ExistingAdmission);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(anyhow!(
                "Timed out waiting for the patient search result to navigate to admitPatient or serviceDetailsIP. Last URL: {}",
                page.url()
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

// Department, Doctor, and Emergency Contact Full Name are required fields on this form.
async fn fill_required_admission_details(page: &Page, emergency_contact_name: &str) -> Result<()> {
    let dept_dropdown =
        dropdown_near_label(page, &Regex::new(r"(?i)^Department\*$").unwrap()).await?;
    select_dropdown_option(
        page,
        &dept_dropdown,
        &Regex::new(r"(?i)^General Medicine$").unwrap(),
    )
    .await?;

    // The Doctor list is scoped to whichever Department was just picked, so it must be
    // re-located fresh rather than assumed to be at a fixed position.
    let doctor_dropdown =
        dropdown_near_label(page, &Regex::new(r"(?i)^Doctor\*$").unwrap()).await?;
    select_dropdown_option(page, &doctor_dropdown, &Regex::new(r"(?i)kishan").unwrap()).await?;

    let full_name_input = page
        .get_by_role(
            AriaRole::Textbox,
            Some(
                GetByRoleOptions::default()
                    .name("e.g., : John Doe")
                    .exact(false),
            ),
        )
        .first();
    type_into(page, &full_name_input, emergency_contact_name).await?;
    Ok(())
}

// Every Room Type this environment offers, confirmed live via its dropdown's option list.
// Male Ward is tried first since it matches the default patient gender created here; the
// rest are fallbacks purely to find an open bed, not a clinically appropriate match.
const ROOM_TYPES_TO_TRY: &[&str] = &[
    "Male Ward",
    "AC- Rooms",
    "ICU",
    "Non AC Room",
    "Female Ward",
];

// Unlike dropdown_near_label (which locates a control by its "Please select..." placeholder
// text), this finds a dropdown control by its label regardless of current value -- needed for
// Room Type and Floor/Block specifically, since select_room_type_and_bed re-opens both after
// a first pick already replaced their placeholders with a chosen value.
async fn control_near_label(page: &Page, label_pattern: &Regex) -> Result<Locator> {
    let label = text_matching(page, label_pattern).await?;
    label.scroll_into_view_if_needed().await?;
    let label_box = label
        .bounding_box()
        .await?
        .ok_or_else(|| anyhow!("Could not find a label matching {label_pattern}."))?;

    let buttons = page.get_by_role(AriaRole::Button, None);
    let count = match tokio::time::timeout(Duration::from_secs(3), buttons.count()).await {
        Ok(r) => r?,
        Err(_) => return Err(anyhow!("Button count timed out.")),
    };
    let mut best: Option<(i32, f64)> = None;
    for i in 0..count as i32 {
        let box_ =
            match tokio::time::timeout(Duration::from_millis(800), buttons.nth(i).bounding_box())
                .await
            {
                Ok(Ok(Some(b))) => b,
                _ => continue,
            };
        let vertical_gap = box_.y - label_box.y;
        if !(0.0..=60.0).contains(&vertical_gap) {
            continue;
        }
        let horizontal_gap = (label_box.x - (box_.x + box_.width))
            .max(box_.x - (label_box.x + label_box.width))
            .max(0.0);
        if horizontal_gap > 300.0 {
            continue;
        }
        let distance = vertical_gap + horizontal_gap;
        if best.map_or(true, |(_, d)| distance < d) {
            best = Some((i, distance));
        }
    }
    let (index, _) = best.ok_or_else(|| {
        anyhow!("Could not find a control near a label matching {label_pattern}.")
    })?;
    Ok(buttons.nth(index))
}

// Room Type -> Floor/Block -> a "Bed Manager" dialog listing individual beds (e.g.
// "WARD-M - 205 - BED1"). Repeated runs (this suite's own past ones included) permanently
// occupy beds with no discharge flow to free them, so a room type that had space yesterday
// can show "All beds are full." today -- try each room type in turn rather than assuming any
// one of them still has room.
async fn select_room_type_and_bed(page: &Page) -> Result<()> {
    for room_type in ROOM_TYPES_TO_TRY {
        eprintln!("[inpatient] trying room type: {room_type}");
        let room_type_control =
            control_near_label(page, &Regex::new(r"(?i)^Room Type\*$").unwrap()).await?;
        select_dropdown_option(
            page,
            &room_type_control,
            &Regex::new(&format!("(?i)^{}$", regex::escape(room_type))).unwrap(),
        )
        .await?;
        eprintln!("[inpatient] selected room type");

        // Only one Floor/Block value is configured per room type in this environment; any
        // one option is fine, so pick whichever renders rather than hardcoding it.
        let floor_block_control =
            control_near_label(page, &Regex::new(r"(?i)^Floor/Block\*?$").unwrap()).await?;
        select_first_dropdown_option(page, &floor_block_control).await?;
        eprintln!("[inpatient] selected floor/block");

        let select_bed = text_matching(page, &Regex::new(r"(?i)^Select Bed$").unwrap()).await?;
        expect(select_bed.clone())
            .with_timeout(Duration::from_secs(10))
            .to_be_visible()
            .await?;

        // Selecting Floor/Block reflows the form to add this button, the same kind of reflow
        // already handled with a settle delay after picking a bed further below -- give it a
        // moment to fully settle into its final position before reading/clicking it, rather
        // than risk bounding_box_when_stable locking onto a still-shifting intermediate layout.
        tokio::time::sleep(Duration::from_millis(500)).await;

        // Confirmed live: this click can silently fail to register (the same class of bug
        // already fixed elsewhere in this file, e.g. add_doctor_note's tab click and
        // discharge_patient's Discharge click) -- a manual replay of the exact same click opens
        // the Bed Manager dialog instantly every time, but the automated click alone sometimes
        // leaves the form untouched with no dialog ever appearing. Retry the click itself rather
        // than trusting one attempt and only waiting longer for a dialog that isn't coming.
        //
        // Confirmed live (root-caused, not just inferred): `expect(...).to_be_visible()` on
        // this crate goes through an "isVisible" protocol call carrying a 30-SECOND server-side
        // auto-wait baked into the crate itself (see bounding_box_when_stable's own comment on
        // this exact quirk) -- a single such check can be too slow/unreliable to resolve within
        // this loop's per-attempt budget even when the dialog opened instantly, making a real,
        // successful click look like a no-op and burn through all 3 retries for nothing. Poll
        // the dialog's own element count directly instead (cheap and timeout-free, the same
        // "poll a fast primitive" approach bounding_box_when_stable already uses over
        // to_be_visible for exactly this reason).
        let bed_manager_dialog = page
            .get_by_role(AriaRole::Dialog, None)
            .filter(FilterOptions::default().has_text("Bed Manager"));
        let mut dialog_shown = false;
        for attempt in 1..=3 {
            if let Err(e) = click_center(page, &select_bed).await {
                eprintln!("[inpatient] clicking \"Select Bed\" failed, will retry: {e}");
            } else {
                // Widened from an earlier 5s: this environment's accumulated test data (dozens
                // of automation admissions from repeated runs) can make the Bed Manager's own
                // backend availability fetch noticeably slower than a client-side dropdown, so a
                // genuinely successful click can still need more than 5s to actually render.
                let poll_deadline = tokio::time::Instant::now() + Duration::from_secs(20);
                while tokio::time::Instant::now() < poll_deadline {
                    if bed_manager_dialog.count().await.unwrap_or(0) > 0 {
                        dialog_shown = true;
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
            if dialog_shown {
                break;
            }
            eprintln!(
                "[inpatient] Select Bed click didn't open the Bed Manager dialog yet, retrying (attempt {attempt})"
            );
        }
        if !dialog_shown {
            // Confirmed live: this exact click can register fine on a manual replay (opening
            // the dialog instantly, sometimes showing "All beds are full." for this room type)
            // while the automated click leaves it never appearing at all -- the same
            // silently-no-op click class documented throughout this file. Rather than aborting
            // the whole admission over one room type's flaky click, treat it the same as "no
            // bed available here" and fall through to the next room type.
            eprintln!(
                "[inpatient] Bed Manager dialog never opened for room type {room_type}, moving to the next room type"
            );
            continue;
        }
        eprintln!("[inpatient] Bed Manager dialog visible");

        let bed_pattern = Regex::new(r"(?i)WARD.*BED\d+").unwrap();
        let bed_option = crate::support::flutter::first_matching(
            &bed_manager_dialog.get_by_role(AriaRole::Button, None),
            &bed_pattern,
        )
        .await?;

        // `first_matching` above already confirmed this element exists and matched the bed
        // pattern via its accessible name -- an additional to_be_visible() check here is both
        // redundant and, per the isVisible quirk documented above, can itself misreport a
        // perfectly real, existing element as not-visible. Just click it directly.
        if let Some(bed_option) = bed_option {
            click_center(page, &bed_option).await?;
            // Picking a bed reflows the rest of the form; reading positions immediately
            // after this click intermittently catches the pre-reflow layout.
            tokio::time::sleep(Duration::from_millis(800)).await;
            return Ok(());
        }

        // "All beds are full." -- close the dialog via its only (unlabeled) button and try
        // the next room type. Same isVisible-quirk fix as the dialog-open check above: poll the
        // dialog's own element count going to zero instead of `expect(...).to_be_hidden()` --
        // that check misreporting a real close as still-open was root-caused as the reason every
        // room type *after* the first one failed outright: a "closed but reported open" dialog
        // led this loop to click the close button 2-3 more times against a dialog that was
        // already gone, and confirmed live that leaves the page's own click-handling broken for
        // the remainder of the run (every subsequent "Select Bed" click on the same page then
        // silently no-ops, exactly the failure pattern observed).
        let mut dialog_closed = false;
        for _ in 1..=3 {
            let close_button = bed_manager_dialog
                .get_by_role(AriaRole::Button, None)
                .first();
            click_center(page, &close_button).await?;
            let poll_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while tokio::time::Instant::now() < poll_deadline {
                if bed_manager_dialog.count().await.unwrap_or(1) == 0 {
                    dialog_closed = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            if dialog_closed {
                break;
            }
        }
        if !dialog_closed {
            return Err(anyhow!("Could not close the full \"Bed Manager\" dialog."));
        }
    }
    Err(anyhow!(
        "No room type had an available bed among {}.",
        ROOM_TYPES_TO_TRY.join(", ")
    ))
}

// Selecting Payment Mode after typing the Advance Amount can leave the amount field
// rendering empty again (a Flutter widget-rebuild side effect, not a real navigation or clear
// action) -- so Payment Mode is selected first, and Advance Amount is filled last, right
// before Submit, to land after any such rebuild rather than before it.
async fn fill_billing_details(page: &Page, advance_amount: &str) -> Result<()> {
    let payment_mode_dropdown =
        dropdown_near_label(page, &Regex::new(r"(?i)^Payment Mode$").unwrap()).await?;
    select_dropdown_option(
        page,
        &payment_mode_dropdown,
        &Regex::new(r"(?i)^cash$").unwrap(),
    )
    .await?;

    let advance_amount_input = page
        .get_by_role(
            AriaRole::Textbox,
            Some(GetByRoleOptions::default().name("00").exact(true)),
        )
        .first();
    type_into(page, &advance_amount_input, advance_amount).await?;
    Ok(())
}

pub async fn admit_patient(page: &Page, emergency_contact_name: &str) -> Result<String> {
    let patient_name = EXISTING_PATIENT_NAME.to_string();

    match open_admission_form_for_patient(page, &patient_name).await? {
        AdmissionSearchDestination::AdmitForm => {}
        AdmissionSearchDestination::ExistingAdmission => {
            eprintln!(
                "[inpatient] fixed patient already has an active admission; discharging it before creating a fresh one"
            );
            discharge_patient(page)
                .await
                .map_err(|e| anyhow!("Could not discharge the fixed patient's existing active admission before admitting them again: {e}"))?;
            match open_admission_form_for_patient(page, &patient_name).await? {
                AdmissionSearchDestination::AdmitForm => {}
                AdmissionSearchDestination::ExistingAdmission => {
                    return Err(anyhow!(
                        "Fixed patient still opened serviceDetailsIP after discharging the existing admission."
                    ));
                }
            }
        }
    }
    fill_required_admission_details(page, emergency_contact_name).await?;
    select_room_type_and_bed(page).await?;
    fill_billing_details(page, "500").await?;

    let submit_button = page
        .get_by_role(
            AriaRole::Button,
            Some(GetByRoleOptions::default().name("Submit").exact(true)),
        )
        .first();
    click_center(page, &submit_button).await?;

    // Submitting redirects back to the Inpatient dashboard's patient list.
    wait_for_url_matching(
        page,
        &Regex::new(r"newHomeAdmin").unwrap(),
        Duration::from_secs(15),
    )
    .await?;
    Ok(patient_name)
}

// After admission, the patient shows up as a row in the Inpatient dashboard's own Patient
// List table -- but `newHomeAdmin` defaults back to the Admin tab's general, cross-module
// Patients List on a fresh navigation (confirmed live: even right after an admission
// redirects here, the visible tab is Admin, not Inpatient). A row matching the patient's name
// exists on *both* lists, so a name-only search without first switching to the Inpatient tab
// can silently find the wrong one -- its Action button opens a different page entirely, not
// serviceDetailsIP. Switch to Inpatient and filter via its own Patient List search box
// (distinct from the search-driven admission-form flow's search box, used before an admission
// exists) to land on the right row.
pub async fn open_patient_from_dashboard_list(page: &Page, patient_name: &str) -> Result<()> {
    let inpatient_tab = page
        .get_by_role(
            AriaRole::Button,
            Some(GetByRoleOptions::default().name("Inpatient").exact(true)),
        )
        .first();
    click_center(page, &inpatient_tab).await?;

    let task_search_box = page
        .get_by_role(
            AriaRole::Textbox,
            Some(
                GetByRoleOptions::default()
                    .name("Search tasks by Patient name")
                    .exact(false),
            ),
        )
        .first();
    expect(task_search_box.clone())
        .with_timeout(Duration::from_secs(15))
        .to_be_visible()
        .await?;
    type_into(page, &task_search_box, patient_name).await?;

    let find_row = || async {
        let row = page
            .get_by_role(
                AriaRole::Row,
                Some(GetByRoleOptions::default().name(patient_name).exact(false)),
            )
            .first();
        expect(row.clone())
            .with_timeout(Duration::from_secs(15))
            .to_be_visible()
            .await?;
        Ok::<_, anyhow::Error>(row)
    };
    find_row().await?;

    // Landing here right off the back of a just-submitted admission (rather than a fresh,
    // separate navigation) can catch a transient overlay/notification still settling in from
    // that submission, which can swallow a single click with no visible error -- retry rather
    // than treat one missed click as fatal. The filtered patient list can also rebuild while the
    // retry loop is running, so re-resolve the row itself on every attempt instead of keeping a
    // row-scoped Locator captured before the first click.
    //
    // The Action control is an unlabeled icon button in Flutter's semantics tree. If the precise
    // button click no-ops, fall back to the right side of the row, which is the visible Action
    // cell area a user would click and is less sensitive to the tiny icon's hit target.
    let service_details_pattern = Regex::new(r"serviceDetailsIP").unwrap();
    for attempt in 1..=6 {
        let row = find_row().await?;
        let action_button = row.get_by_role(AriaRole::Button, None).first();
        if let Err(e) = click_center(page, &action_button).await {
            eprintln!(
                "[inpatient] row action button click failed, retrying (attempt {attempt}): {e}"
            );
            tokio::time::sleep(Duration::from_millis(500)).await;
            continue;
        }
        if wait_for_url_matching(page, &service_details_pattern, Duration::from_secs(3))
            .await
            .is_ok()
        {
            return Ok(());
        }

        if let Some(row_box) = row.bounding_box().await? {
            page.mouse()
                .click(
                    row_box.x + row_box.width - 24.0,
                    row_box.y + row_box.height / 2.0,
                    None,
                )
                .await?;
        }
        if wait_for_url_matching(page, &service_details_pattern, Duration::from_secs(3))
            .await
            .is_ok()
        {
            return Ok(());
        }
        if attempt == 6 {
            return Err(anyhow!(
                "Clicking the patient row's action button never navigated to serviceDetailsIP. Last URL: {}",
                page.url()
            ));
        }
        eprintln!("[inpatient] row action click didn't navigate yet, retrying (attempt {attempt})");
    }
    Ok(())
}

// Doctor's Note is a 4-step SOAP wizard (Subjectives -> Objectives -> Assessments -> Plans),
// each with its own "Save" that persists just that step and auto-advances to the next --
// confirmed live that saving just the first step already writes a "Symptoms/Complaints
// Updated" entry into the patient's Timeline, so a single Subjective-step note is already a
// complete, standalone doctor's note. The other three steps are for a fuller clinical note this
// suite has no real content for (same reasoning as discharge_patient skipping deep clinical
// narrative elsewhere), so this only fills Chief Complaints and saves.
pub async fn add_doctor_note(page: &Page, note: &str) -> Result<()> {
    let doctor_note_tab = page
        .get_by_role(
            AriaRole::Button,
            Some(
                GetByRoleOptions::default()
                    .name("Doctor's Note")
                    .exact(true),
            ),
        )
        .first();

    // Landing here right after a prior action elsewhere on the page (e.g. the just-navigated
    // action-button click in open_patient_from_dashboard_list) can catch a transient overlay
    // still settling, which swallows this click with no visible error (the same class of bug
    // already known throughout this file, e.g. discharge_patient's Discharge click below) --
    // retry until the tab's own content actually renders, rather than trust one click landed.
    //
    // Confirmed live: click_center itself can also error outright rather than silently no-op
    // (bounding_box_when_stable giving up on a not-yet-settled page right after a fresh
    // navigation) -- a bare `click_center(...).await?` here would let that first-attempt error
    // escape straight past this retry loop instead of being retried, which is exactly what was
    // observed live. Swallow a click error the same way save_all_parameters in lab.rs already
    // does, and let the loop's own next iteration retry it.
    let chief_complaints_pattern = Regex::new(r"(?i)^Chief Complaints$").unwrap();
    let mut chief_complaints = None;
    for attempt in 1..=3 {
        if let Err(e) = click_center(page, &doctor_note_tab).await {
            eprintln!("[inpatient] clicking \"Doctor's Note\" failed, will retry: {e}");
        } else if let Ok(input) = textbox_near_label(page, &chief_complaints_pattern).await {
            if expect(input.clone())
                .with_timeout(Duration::from_secs(5))
                .to_be_visible()
                .await
                .is_ok()
            {
                chief_complaints = Some(input);
                break;
            }
        }
        eprintln!(
            "[inpatient] Doctor's Note click didn't render Chief Complaints yet, retrying (attempt {attempt})"
        );
    }
    let chief_complaints = chief_complaints.ok_or_else(|| {
        anyhow!("Clicking \"Doctor's Note\" never rendered the Chief Complaints field.")
    })?;
    type_into_verified(page, &chief_complaints, note).await?;

    let save_button = page
        .get_by_role(
            AriaRole::Button,
            Some(GetByRoleOptions::default().name("Save").exact(true)),
        )
        .first();
    click_center(page, &save_button).await?;

    // Verify the save actually landed (rather than trust the click) by waiting for the
    // Timeline entry it's confirmed live to produce.
    text_matching_within(page, &Regex::new(r"(?i)Symptoms/Complaints Updated").unwrap(), Duration::from_secs(10))
        .await
        .map_err(|e| anyhow!("Saving the doctor's note never produced a \"Symptoms/Complaints Updated\" timeline entry: {e}"))?;
    Ok(())
}

// Selects all and deletes before typing, unlike type_into_verified's own clear (which only
// kicks in starting on its *second* attempt) -- for a field that can genuinely already hold a
// settled, non-empty value the moment this is called, not just an empty placeholder.
async fn clear_and_type(page: &Page, input: &Locator, value: &str) -> Result<()> {
    click_center(page, input).await?;
    page.keyboard().press("Control+A", None).await?;
    page.keyboard().press("Backspace", None).await?;
    type_into_verified(page, input, value).await
}

// The Billing tab's own default sub-tab (confusingly also named "Billing", distinct from the
// Final Bill sub-tab submit_final_bill operates on) has a free-text "Add Items to Bill" search
// -- for one-off add-on charges (e.g. a dressing, a procedure) beyond the fixed Room Charges
// line. Confirmed live: selecting a suggestion does NOT repopulate the search box with the
// item's full name (it keeps whatever was typed) and does NOT auto-fill a price -- Quantity and
// Amount (Per Qty) are plain manual fields exactly like a staff member would fill them in.
// `item_name` is used both as the search text and to pick the matching suggestion, so pass
// enough of the item's real catalog name (as shown in the suggestion list) to disambiguate it.
//
// Confirmed live via a debug screenshot: this search box's placeholder (and so its
// accessible name, which this crate derives from the placeholder when empty) rotates between
// at least "Find the item" and "Search or enter ser[vice]..." -- a get_by_role name lookup on
// either string only matches whichever phase the animation happens to be in at that instant,
// which is exactly why this box intermittently "never rendered" even though the tab click
// underneath it worked every time. Located positionally via its stable "Item Name" label
// instead, the same fix already used elsewhere in this suite for fields with unstable names.
pub async fn add_billing_item(
    page: &Page,
    item_name: &str,
    quantity: &str,
    amount_per_qty: &str,
) -> Result<()> {
    let billing_tab = page
        .get_by_role(
            AriaRole::Button,
            Some(GetByRoleOptions::default().name("Billing").exact(true)),
        )
        .first();
    let item_name_label = Regex::new(r"(?i)^Item Name$").unwrap();

    // Same silently-no-op click risk as add_doctor_note's tab click above, right after whatever
    // ran just before this (e.g. a Doctor's Note Save) -- retry until the target tab's own
    // content actually renders rather than trust one click landed. Also swallows a click_center
    // error outright rather than propagating it past this loop via `?`, for the same reason
    // documented on add_doctor_note's identical retry loop above.
    let mut item_search_box = None;
    for attempt in 1..=3 {
        if let Err(e) = click_center(page, &billing_tab).await {
            eprintln!("[inpatient] clicking \"Billing\" failed, will retry: {e}");
        } else if let Ok(input) = textbox_near_label(page, &item_name_label).await {
            if expect(input.clone())
                .with_timeout(Duration::from_secs(5))
                .to_be_visible()
                .await
                .is_ok()
            {
                item_search_box = Some(input);
                break;
            }
        }
        eprintln!(
            "[inpatient] Billing click didn't render \"Item Name\" yet, retrying (attempt {attempt})"
        );
    }
    let item_search_box = item_search_box.ok_or_else(|| {
        anyhow!("Clicking \"Billing\" never rendered the \"Item Name\" search box.")
    })?;
    type_into_verified(page, &item_search_box, item_name).await?;

    let suggestion_pattern = Regex::new(&format!("(?i){}", regex::escape(item_name))).unwrap();
    let suggestion = first_matching(
        &page.get_by_role(AriaRole::Button, None),
        &suggestion_pattern,
    )
    .await?
    .ok_or_else(|| {
        anyhow!("No item suggestion matching \"{item_name}\" appeared in Add Items to Bill.")
    })?;
    click_center(page, &suggestion).await?;

    // Confirmed live (root-caused via a manual step-by-step reproduction, not just inferred):
    // selecting a suggestion triggers an asynchronous catalog-price auto-fill into Amount (Per
    // Qty) that lands *after* a real delay of up to a couple seconds -- not immediately, so a
    // check right after the click sees it still empty. Typing our own value before that
    // auto-fill lands races it: the catalog digits (e.g. "250") land mid-keystroke and our own
    // typed text (e.g. "500") ends up appended after them ("250500") rather than replacing
    // them, since a plain click+type doesn't select-all first. Waiting here for the field to
    // stop changing (or time out) before touching it at all is what actually avoids the race,
    // rather than trying to out-clever the timing with clear+retype after the fact.
    let amount_input =
        textbox_near_label(page, &Regex::new(r"(?i)^Amount \(Per Qty\)$").unwrap()).await?;
    let mut previous_value = amount_input.input_value(None).await.unwrap_or_default();
    let settle_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let current_value = amount_input.input_value(None).await.unwrap_or_default();
        if current_value == previous_value || tokio::time::Instant::now() >= settle_deadline {
            break;
        }
        previous_value = current_value;
    }

    // Clear explicitly (rather than relying on type_into_verified's own clear, which only
    // kicks in starting on its *second* attempt) since the field can genuinely already hold the
    // settled catalog value at this point, not just an empty placeholder.
    let quantity_input = textbox_near_label(page, &Regex::new(r"(?i)^Quantity$").unwrap()).await?;
    clear_and_type(page, &quantity_input, quantity).await?;
    clear_and_type(page, &amount_input, amount_per_qty).await?;

    // Total Amount is left as whatever the app shows (confirmed live: clicking Add works fine
    // with it still blank on screen -- the app computes the billed amount from Quantity *
    // Amount itself on Add, Total Amount is not a precondition).
    //
    // Confirmed live (root-caused via direct DOM inspection, not just inferred): with Quantity
    // and Amount both already holding the exact right values, get_by_role(name="Add").first()
    // still reliably threw "Element never had a nonzero bounding box" every single time
    // automated -- while manually clicking the visually identical, on-screen "Add" button at
    // that exact moment worked instantly, every time. That gap (not a timing/settle issue, since
    // waiting longer never helped) means .first() was resolving to a different, zero-sized node
    // than the one actually on screen -- the same class of "duplicate accessible name" problem
    // already solved elsewhere in this suite for other unlabeled/ambiguous buttons (e.g. Room
    // Charges' own unlabeled "+"). Located positionally instead, right of the "Total Amount"
    // label, via the same button_right_of helper already proven for exactly that.
    let total_amount_label =
        text_matching(page, &Regex::new(r"(?i)^Total Amount$").unwrap()).await?;
    let total_amount_label_box = total_amount_label
        .bounding_box()
        .await?
        .ok_or_else(|| anyhow!("Could not read a bounding box for the Total Amount label."))?;
    let add_button = button_right_of(page, &total_amount_label_box).await?;
    click_center(page, &add_button).await?;

    // Deliberately not verified against this page's own DOM afterward. Extensively confirmed
    // live across several different verification strategies (a role/name Locator, a hand-built
    // regex over accessible names, a direct `document.querySelectorAll` DOM query, even a full
    // page reload + refetch) that a newly added row never becomes visible to *this* page's own
    // session no matter how long anything waits (confirmed by literally polling the raw DOM
    // every 2s for 90+ seconds) -- yet the write itself lands promptly, since a completely
    // separate, fresh navigation to the same admission always shows it immediately. That's a
    // client-side rendering gap in the app, not something this suite can wait out. Retrying the
    // "didn't verify" case by clicking "Add" again was tried and (confirmed live) does NOT
    // no-op the way a genuinely empty form would -- it produced a second, duplicate line for the
    // same item on the same admission. A short fixed settle is the least-bad option: enough for
    // the request to go out, without a broken verification loop that actively causes duplicates.
    tokio::time::sleep(Duration::from_secs(2)).await;
    Ok(())
}

// Room Charges starts unbilled (Subtotal Rs. 0) on a freshly admitted patient -- the "+"
// button next to it adds it to the bill. This assumes that starting state: on a patient that
// already has Room Charges billed, the same button has become a delete icon, so calling this
// again would remove them instead of adding them.
//
// admit_patient always pays a fixed Rs. 500 advance, Room Charges is Rs. 500/day, and the full
// inpatient test adds one Rs. 500 billing item -- so the expected same-day balance is Rs. 500.
// When a "Collect Payment" form appears, fill the amount explicitly, leave Cash selected, and
// set Print Receipt to "No": selecting Yes tries to upload a PDF receipt to Firebase Storage,
// which 403s in this environment (the bill still submits and the payment still records either
// way, but Yes leaves a failed upload behind).
pub async fn submit_final_bill(page: &Page, generated_by: &str) -> Result<()> {
    let billing_tab = page
        .get_by_role(
            AriaRole::Button,
            Some(GetByRoleOptions::default().name("Billing").exact(true)),
        )
        .first();
    click_center(page, &billing_tab).await?;

    let final_bill_tab = page
        .get_by_role(
            AriaRole::Button,
            Some(GetByRoleOptions::default().name("Final Bill").exact(true)),
        )
        .first();
    expect(final_bill_tab.clone())
        .with_timeout(Duration::from_secs(15))
        .to_be_visible()
        .await?;
    click_center(page, &final_bill_tab).await?;

    let room_charges_label =
        text_matching(page, &Regex::new(r"(?i)^Room\s*Charges$").unwrap()).await?;
    let room_charges_box = room_charges_label
        .bounding_box()
        .await?
        .ok_or_else(|| anyhow!("Could not read a bounding box for the Room Charges label."))?;
    let add_room_charges = button_right_of(page, &room_charges_box).await?;
    click_center(page, &add_room_charges).await?;

    let needs_payment = text_matching_within(
        page,
        &Regex::new(r"(?i)Collect Rs\.").unwrap(),
        Duration::from_secs(5),
    )
    .await;
    if needs_payment.is_ok() {
        let amount_input = textbox_near_label(page, &Regex::new(r"(?i)^Amount$").unwrap()).await?;
        clear_and_type(page, &amount_input, "500").await?;

        // Confirmed live via direct DOM inspection: this field's placeholder (and so its
        // accessible name, empty when unfocused with no value) is NOT a fixed "Eg. John Doe" --
        // every <input> on the page showed an empty placeholder/aria-label at a moment when the
        // "Generated By*" label and its textbox were both clearly visible on screen. The same
        // rotating/animated-placeholder instability already root-caused for the item search box
        // in add_billing_item ("Find the item" vs "Search or enter ser[vice]..."). Located
        // positionally via the stable "Generated By*" label instead, the same fix already
        // proven there.
        let generated_by_input =
            textbox_near_label(page, &Regex::new(r"(?i)^Generated By:?\*?$").unwrap()).await?;
        expect(generated_by_input.clone())
            .with_timeout(Duration::from_secs(10))
            .to_be_visible()
            .await?;
        type_into_verified(page, &generated_by_input, generated_by).await?;

        let print_receipt_no = page
            .get_by_role(
                AriaRole::Group,
                Some(GetByRoleOptions::default().name("No").exact(true)),
            )
            .first();
        click_center(page, &print_receipt_no).await?;

        let submit_button = button_matching(page, &Regex::new(r"(?i)^Submit").unwrap()).await?;
        click_center(page, &submit_button).await?;
    }

    // Either path -- collecting a balance via Submit, or Room Charges already being fully
    // covered by the advance -- ends with the same settled summary.
    text_matching(page, &Regex::new(r"(?i)Net payable").unwrap()).await?;
    Ok(())
}

async fn generate_ai_discharge_summary(page: &Page) -> Result<()> {
    let generate_ai = page
        .get_by_role(
            AriaRole::Button,
            Some(
                GetByRoleOptions::default()
                    .name("Generate AI Summary")
                    .exact(true),
            ),
        )
        .first();
    let final_diagnosis_label = Regex::new(r"(?i)^Final Diagnosis:\*$").unwrap();

    for attempt in 1..=3 {
        if let Err(e) = click_center(page, &generate_ai).await {
            eprintln!("[inpatient] clicking \"Generate AI Summary\" failed, will retry: {e}");
        } else {
            let poll_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
            while tokio::time::Instant::now() < poll_deadline {
                if let Ok(input) = textbox_near_label(page, &final_diagnosis_label).await {
                    if !input
                        .input_value(None)
                        .await
                        .unwrap_or_default()
                        .trim()
                        .is_empty()
                    {
                        return Ok(());
                    }
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
        eprintln!(
            "[inpatient] AI discharge summary did not populate yet, retrying (attempt {attempt})"
        );
    }

    eprintln!(
        "[inpatient] AI discharge summary did not populate required fields; filling required summary fields manually"
    );
    Ok(())
}

// Final Diagnosis, History, Investigations, Treatment Given, Course in Hospital, and Review
// are all required on the Discharge Summary form (confirmed live: each shows its own "...  is
// required" validation error until filled). The test clicks Generate AI Summary first, then
// only fills any required field the AI leaves empty, preserving generated content when it lands.
async fn fill_discharge_summary(page: &Page) -> Result<()> {
    generate_ai_discharge_summary(page).await?;

    let fields: &[(&str, &str)] = &[
        (r"(?i)^Final Diagnosis:\*$", "Acute viral fever, resolved"),
        (
            r"(?i)^History:\*$",
            "Patient presented with fever and was admitted for observation.",
        ),
        (
            r"(?i)^Investigations\*$",
            "Complete Blood Count - Hb 12.5 g/dL, WBC 8,200",
        ),
        (r"(?i)^Treatment Given:\*$", "IV fluids, Paracetamol 650 mg"),
        (
            r"(?i)^Course in Hospital:\*$",
            "Patient improved with treatment, vitals stabilized, no complications",
        ),
        (
            r"(?i)^Review:\*$",
            "Review after 7 days or earlier if symptoms worsen",
        ),
    ];
    for (label_pattern, value) in fields {
        let input = textbox_near_label(page, &Regex::new(label_pattern).unwrap()).await?;
        if input
            .input_value(None)
            .await
            .unwrap_or_default()
            .trim()
            .is_empty()
        {
            clear_and_type(page, &input, value).await?;
        }
    }

    // Leaving "Print/View discharge summary" checked tries to upload a PDF to Firebase Storage
    // on save -- the same 403 this suite already avoids via the Final Bill's Print Receipt
    // (see submit_final_bill). It's the only checkbox on this form, so no label-based lookup
    // is needed to find it.
    let print_view_checkbox = page.get_by_role(AriaRole::Checkbox, None).first();
    if print_view_checkbox.is_checked().await.unwrap_or(false) {
        click_center(page, &print_view_checkbox).await?;
    }

    let save_summary = page
        .get_by_role(
            AriaRole::Button,
            Some(GetByRoleOptions::default().name("Save Summary").exact(true)),
        )
        .first();

    // Saving replaces "Skip Discharge Summary" with "Generate AI Summary" only -- verify that
    // transition happened rather than trust the click landed. Confirmed live: this click can
    // silently fail to register just like every other unretried click already fixed elsewhere
    // on this page (e.g. the Doctor's Note/Billing tab clicks and discharge_patient's Discharge
    // click below) -- retry rather than assume one click landed.
    //
    // Confirmed live (root-caused, not just inferred): `expect(...).to_be_hidden()` on this
    // crate goes through the same "isVisible" protocol call carrying a 30-SECOND server-side
    // auto-wait documented on bounding_box_when_stable -- a real, successful save can look like
    // it never hid "Skip Discharge Summary" simply because this check itself is too
    // slow/unreliable to resolve within a per-attempt budget, not because the save failed. Poll
    // the element's own count directly instead (cheap and timeout-free), the same fix already
    // applied to the Bed Manager dialog check in select_room_type_and_bed above.
    let skip_summary = page
        .get_by_role(
            AriaRole::Button,
            Some(
                GetByRoleOptions::default()
                    .name("Skip Discharge Summary")
                    .exact(true),
            ),
        )
        .first();
    let mut saved = false;
    for attempt in 1..=3 {
        if let Err(e) = click_center(page, &save_summary).await {
            // Confirmed live: a prior attempt's click can have actually saved successfully just
            // slower than this loop's own check waited for -- by the time a retry lands, "Save
            // Summary" itself is already gone (replaced by "Generate AI Summary"), so
            // click_center errors here not because saving failed but because it already
            // succeeded. Re-check the real hidden-state before concluding otherwise, rather than
            // leaving `saved` stuck at its stale prior value.
            eprintln!(
                "[inpatient] clicking \"Save Summary\" failed, checking whether an earlier click already saved it: {e}"
            );
        }
        let poll_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while tokio::time::Instant::now() < poll_deadline {
            if skip_summary.count().await.unwrap_or(1) == 0 {
                saved = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if saved {
            break;
        }
        eprintln!(
            "[inpatient] \"Save Summary\" click didn't hide \"Skip Discharge Summary\" yet, retrying (attempt {attempt})"
        );
    }
    if !saved {
        return Err(anyhow!(
            "Saving the discharge summary never hid \"Skip Discharge Summary\" after retrying."
        ));
    }
    Ok(())
}

// Discharges the patient after writing a real Discharge Summary (see fill_discharge_summary).
// This is what frees the patient up for their next admission in a subsequent run -- admitting
// an already-admitted patient routes to a "view admission" page instead of the admit form.
pub async fn discharge_patient(page: &Page) -> Result<()> {
    let discharge_tab = page
        .get_by_role(
            AriaRole::Button,
            Some(GetByRoleOptions::default().name("Discharge").exact(true)),
        )
        .first();
    click_center(page, &discharge_tab).await?;

    fill_discharge_summary(page).await?;

    // The tab just clicked above and this form's own submit button are both named exactly
    // "Discharge" -- get_by_role(..., name="Discharge") would ambiguously match the tab too, so
    // this locates the button positionally, next to its "Discharge Patient" section heading,
    // the same way Room Type/Floor Block controls are located in select_room_type_and_bed.
    let discharge_button =
        control_near_label(page, &Regex::new(r"(?i)^Discharge Patient$").unwrap()).await?;

    // This click can silently fail to register (confirmed live elsewhere on this page: a
    // button can be reached fine but stay on its untouched initial state, no warning dialog
    // ever appearing, with the discharge never happening despite the test reporting success)
    // -- retry rather than assume one click landed.
    let discharge_warning = page.get_by_role(AriaRole::Alertdialog, None).first();
    let mut dialog_shown = false;
    for attempt in 1..=3 {
        click_center(page, &discharge_button).await?;
        dialog_shown = expect(discharge_warning.clone())
            .with_timeout(Duration::from_secs(5))
            .to_be_visible()
            .await
            .is_ok();
        if dialog_shown {
            break;
        }
        eprintln!(
            "[inpatient] Discharge click didn't open a dialog yet, retrying (attempt {attempt})"
        );
    }
    if !dialog_shown {
        return Err(anyhow!(
            "Clicking \"Discharge\" never opened its confirmation dialog."
        ));
    }

    // Confirms whichever warning dialog(s) this triggers -- "Final bill is not generated"
    // (confirmed live: shows up regardless of the Final Bill's Print Receipt choice or whether
    // it's actually settled) followed by a second dialog warning that pending scheduled tasks
    // will be deleted.
    for _ in 0..2 {
        let confirm = page
            .get_by_role(
                AriaRole::Button,
                Some(GetByRoleOptions::default().name("Confirm").exact(true)),
            )
            .first();
        let shown = expect(confirm.clone())
            .with_timeout(Duration::from_secs(5))
            .to_be_visible()
            .await
            .is_ok();
        if !shown {
            break;
        }
        click_center(page, &confirm).await?;
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    // Confirming successfully navigates away from serviceDetailsIP back to the dashboard --
    // verify that actually happened rather than trust the confirm clicks landed.
    wait_for_url_matching(
        page,
        &Regex::new(r"newHomeAdmin").unwrap(),
        Duration::from_secs(15),
    )
    .await
    .map_err(|e| anyhow!("Confirming discharge never navigated away from serviceDetailsIP: {e}"))?;

    Ok(())
}
