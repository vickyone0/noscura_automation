use crate::support::flutter::{
    button_right_of, click_center, text_below, text_matching, textbox_near_label, type_into,
    type_into_verified, wait_for_url_matching,
};
use anyhow::{Result, anyhow};
use playwright_rs::expect;
use playwright_rs::protocol::locator::{AriaRole, GetByRoleOptions};
use playwright_rs::protocol::page::Page;
use regex::Regex;
use std::time::Duration;

// Searching a patient shows a single result card with an unlabeled arrow icon (no "Proceed"
// text, unlike the Outpatient booking flow) -- located relative to the patient's name text
// rather than by role+name.
async fn open_lab_booking_for_patient(page: &Page, patient_name: &str) -> Result<()> {
    let lab_tab = page
        .get_by_role(
            AriaRole::Button,
            Some(GetByRoleOptions::default().name("Laboratory").exact(true)),
        )
        .first();
    expect(lab_tab.clone())
        .with_timeout(Duration::from_secs(15))
        .to_be_visible()
        .await?;
    click_center(page, &lab_tab).await?;

    // This field's accessible name becomes whatever was typed once it has a value (its
    // aria-label isn't a fixed placeholder), so it's targeted positionally rather than by
    // placeholder text.
    let search_box = page.get_by_role(AriaRole::Textbox, None).first();
    expect(search_box.clone())
        .with_timeout(Duration::from_secs(15))
        .to_be_visible()
        .await?;
    type_into_verified(page, &search_box, patient_name).await?;

    // The patient's name can already be showing further down in the (unfiltered, still
    // loading) task list before the debounced search even returns -- text_below needs the
    // search-result card to already be there to succeed (it must sit just below the search
    // box, not wherever DOM order happens to put a same-named task-list row), so retry it
    // directly until a genuinely-nearby match shows up.
    let name_pattern = Regex::new(&format!("(?i)^{}$", regex::escape(patient_name))).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let result_name = loop {
        match text_below(page, &search_box, &name_pattern, 150.0).await {
            Ok(found) => break found,
            Err(e) => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(e);
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        }
    };
    let result_box = result_name
        .bounding_box()
        .await?
        .ok_or_else(|| anyhow!("Could not read a bounding box for the search result."))?;
    let result_action = button_right_of(page, &result_box).await?;

    // This click reliably navigates in a plain script driving the same page, but not
    // consistently under the Playwright test runner against this live site -- retry it
    // rather than the whole test.
    for attempt in 1..=3 {
        click_center(page, &result_action).await?;

        // If the patient already has a pending lab task, a dialog asks whether to view it
        // or book another one anyway -- proceed with a new booking rather than getting
        // stuck on it.
        let confirm_button = page
            .get_by_role(
                AriaRole::Button,
                Some(GetByRoleOptions::default().name("Confirm").exact(true)),
            )
            .first();
        let dialog_shown = expect(confirm_button.clone())
            .with_timeout(Duration::from_secs(5))
            .to_be_visible()
            .await
            .is_ok();
        if dialog_shown {
            click_center(page, &confirm_button).await?;
        }

        let navigated = wait_for_url_matching(
            page,
            &Regex::new(r"serviceDetailsLab").unwrap(),
            Duration::from_secs(5),
        )
        .await
        .is_ok();
        if navigated {
            return Ok(());
        }
        if attempt == 3 {
            return Err(anyhow!(
                "Did not navigate to the lab booking form after {attempt} attempts."
            ));
        }
    }
    Ok(())
}

// The Test Name field is an autocomplete, same shape as the medicine field in the
// consultation flow: typing alone doesn't add anything, a suggestion has to be selected.
// Selecting one auto-fills Description and Amount from the catalog entry.
async fn add_lab_test(page: &Page, test_name: &str) -> Result<()> {
    let test_name_input = page
        .get_by_role(
            AriaRole::Textbox,
            Some(GetByRoleOptions::default().name("e.g., : CBC").exact(false)),
        )
        .first();
    expect(test_name_input.clone())
        .with_timeout(Duration::from_secs(10))
        .to_be_visible()
        .await?;
    type_into(page, &test_name_input, test_name).await?;

    let suggestion = page
        .get_by_role(
            AriaRole::Button,
            Some(GetByRoleOptions::default().name(test_name).exact(true)),
        )
        .first();
    expect(suggestion.clone())
        .with_timeout(Duration::from_secs(10))
        .to_be_visible()
        .await?;
    click_center(page, &suggestion).await?;

    // Selecting a suggestion triggers Description/Amount to populate asynchronously, and
    // hitting that mid-churn can stall or land on the wrong button if the row's position
    // drifted since typing began. Let the fields finish settling first, then anchor off the
    // "Amount*" label, which keeps both a fixed name and a fixed position (unlike the Test
    // Name/Amount fields themselves, which switch from textbox to button-like display once a
    // suggestion is selected).
    tokio::time::sleep(Duration::from_secs(1)).await;
    let amount_label = text_matching(page, &Regex::new(r"(?i)^Amount\*$").unwrap()).await?;
    expect(amount_label.clone())
        .with_timeout(Duration::from_secs(10))
        .to_be_visible()
        .await?;
    let amount_label_box = amount_label
        .bounding_box()
        .await?
        .ok_or_else(|| anyhow!("Could not read a bounding box for the Amount label."))?;

    // The "+" action button that commits this row to the billing table below is unlabeled --
    // it sits to the right of the Amount field/label, on the same row.
    let add_button = button_right_of(page, &amount_label_box).await?;
    click_center(page, &add_button).await?;

    // Confirm the row actually landed in the billing table before moving on, rather than
    // discovering a missed click much later at Submit time. Flutter merges the whole payment
    // summary into one text node, so match the amount as a substring rather than anchoring
    // to the start of the text.
    let total_shown = text_matching(page, &Regex::new(r"Rs\.\s*250").unwrap()).await?;
    expect(total_shown)
        .with_timeout(Duration::from_secs(10))
        .to_be_visible()
        .await?;
    Ok(())
}

pub async fn book_lab_test(
    page: &Page,
    patient_name: &str,
    test_name: &str,
    doctor_name: &str,
) -> Result<()> {
    open_lab_booking_for_patient(page, patient_name).await?;
    add_lab_test(page, test_name).await?;

    // Matches the TS reference (plain typeInto, no verification): confirmed live that
    // type_into_verified's *retry* can itself fail here -- the field can become briefly
    // unstable right after typing (from the billing table still settling), so by the time a
    // retry re-clicks to recover from an input_value() mismatch, the field has moved/been
    // replaced again and even the retry's own visibility check times out. Trying to add
    // verification here trades a rare dropped-input risk for a more frequent, harder failure.
    let doctor_input = page
        .get_by_role(
            AriaRole::Textbox,
            Some(
                GetByRoleOptions::default()
                    .name("Eg. John Doe")
                    .exact(false),
            ),
        )
        .first();
    type_into(page, &doctor_input, doctor_name).await?;

    let submit_button = page
        .get_by_role(
            AriaRole::Button,
            Some(GetByRoleOptions::default().name("Submit").exact(true)),
        )
        .first();
    click_center(page, &submit_button).await?;

    // Submitting redirects back to the Laboratory dashboard's task list.
    wait_for_url_matching(
        page,
        &Regex::new(r"newHomeAdmin").unwrap(),
        Duration::from_secs(15),
    )
    .await?;
    Ok(())
}

// After book_lab_test redirects back here, the freshly booked test shows up as a row in "List
// of Tasks" (a different table from the Outpatient one, on the same Laboratory dashboard).
// Confirmed live: counting every button in the row (role Button, no filtering, across both
// cells), index 0 is a row-select checkbox in the leading cell, index 1 is an eye-slash icon in
// the Action cell, and index 2 is a flask/test-tube icon tooltipped "Collect Sample" -- so
// `.nth(2)` is the flask, not `.nth(1)` (confirmed live: clicking `.nth(1)` -- the eye-slash --
// failed with "Element never had a nonzero bounding box", apparently a zero-size semantics
// wrapper around that icon specifically). Same "count every button positionally" approach
// already used for the consultation task list's row actions in consultation.rs's
// enter_appointment, just with a different index for this table's slightly different column
// layout. A third, message-style icon was seen once during manual live poking, but only after
// that row had already been selected via its checkbox -- a fresh, unselected row (the state
// this always starts from) has just the two.
//
// Confirmed live: clicking the flask does NOT navigate anywhere -- it marks the sample
// collected in place and the *same position* in the row flips from the flask icon to a
// different "Upload" icon, staying on this dashboard. A second click on that same position (now
// Upload) is what actually navigates to the Upload Report screen at /serviceDetailsLab. So this
// is a real two-click sequence, not one click plus a wait.
async fn open_lab_report_for_patient(page: &Page, patient_name: &str) -> Result<()> {
    eprintln!("[lab] entering open_lab_report_for_patient");
    let lab_tab = page
        .get_by_role(
            AriaRole::Button,
            Some(GetByRoleOptions::default().name("Laboratory").exact(true)),
        )
        .first();
    expect(lab_tab.clone())
        .with_timeout(Duration::from_secs(15))
        .to_be_visible()
        .await?;
    click_center(page, &lab_tab).await?;
    eprintln!("[lab] clicked Laboratory tab");

    // Confirmed live: switching tabs re-renders this whole dashboard from a fresh Firestore
    // query, in (at least) two passes -- an initial one, then a second once real data has
    // loaded. `expect(...).to_be_visible()` below can pass against the *first* pass's search
    // box node, which is then replaced by the second pass's before click_center gets to it,
    // leaving click_center's own bounding-box read pointed at an already-detached node
    // ("Element never had a nonzero bounding box"). Give the tab switch's reflow a moment to
    // settle before resolving the search box at all, the same way this suite already waits out
    // similar post-navigation reflows elsewhere.
    tokio::time::sleep(Duration::from_millis(800)).await;

    let task_search_box = page
        .get_by_role(
            AriaRole::Textbox,
            Some(
                GetByRoleOptions::default()
                    .name("Search tasks by Transaction ID")
                    .exact(false),
            ),
        )
        .first();
    expect(task_search_box.clone())
        .with_timeout(Duration::from_secs(15))
        .to_be_visible()
        .await?;
    // Deliberately plain type_into, not type_into_verified -- confirmed live (the exact same
    // issue already documented on the task search box in consultation.rs's enter_appointment):
    // typing here successfully filters the list a moment later, and that filtering reflow can
    // relocate/replace the search box's own DOM node. type_into_verified's input_value() re-read
    // can then see a stale/mismatched value and "recover" by clicking to retype -- right into
    // where the box used to be, which fails with "Element never had a nonzero bounding box"
    // even though the original type actually landed fine (confirmed live via screenshot: the
    // typed text and filtered rows were both visibly correct at the moment this failed). The
    // row-existence retry loop below already tolerates the filter taking a moment to apply, so
    // no separate verification is needed here.
    type_into(page, &task_search_box, patient_name).await?;
    eprintln!("[lab] typed patient name into task search");

    // A reused test patient like EXISTING_PATIENT_NAME accumulates multiple rows in this list
    // across repeated suite runs -- confirmed live: a plain first_matching (scanning front to
    // back) lands on whichever one comes first in DOM order, which is the *oldest* row, not the
    // task this run just booked (confirmed live: freshly booked tasks are appended at the end --
    // an existing 8:08 AM row stayed first while a newly booked 8:30 AM row for the same patient
    // appeared second, and first_matching's front-to-back scan picked the stale 8:08 AM one,
    // whose row shape has since changed enough from having already been opened once that acting
    // on it failed with "Element never had a nonzero bounding box"). Scan from the end instead so
    // the fresh booking wins over any older rows for the same patient.
    let row_pattern = Regex::new(&format!("(?is){}", regex::escape(patient_name))).unwrap();
    let find_row = || async {
        let rows = page.get_by_role(AriaRole::Row, None);
        let count = rows.count().await?;
        for i in (0..count as i32).rev() {
            let item = rows.nth(i);
            let name = match item.get_attribute("aria-label").await.ok().flatten() {
                Some(label) if !label.is_empty() => label,
                _ => item.inner_text().await.unwrap_or_default(),
            };
            if row_pattern.is_match(&name) {
                return Ok::<_, anyhow::Error>(Some(item));
            }
        }
        Ok(None)
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        if find_row().await?.is_some() {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(anyhow!(
                "Could not find a Laboratory task-list row matching {row_pattern}."
            ));
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    eprintln!("[lab] found matching row, entering click retry loop");

    // Confirmed live: this whole task list re-renders from a Firestore realtime snapshot on any
    // change (including the "mark collected" state change the first click below causes), which
    // can detach the row-scoped Locator obtained before that click -- reusing it for the second
    // click then failed with "Element never had a nonzero bounding box" even though the row
    // itself was still right there, just rebuilt as new DOM nodes. Re-run find_row from scratch
    // on every attempt below (not just the button lookup within a cached row) so each click acts
    // on a Locator resolved against the *current* DOM.
    //
    // The flip from the flask ("Collect Sample") to the Upload icon also isn't instant, which is
    // the other reason this retries rather than doing one click, one wait, one second click: a
    // fixed sleep that's too short leaves the second click hitting the still-flask icon again (a
    // no-op) rather than Upload.
    let mut navigated = false;
    for attempt in 1..=6 {
        let row = find_row().await?.ok_or_else(|| {
            anyhow!("Row matching {row_pattern} disappeared from the task list mid-retry.")
        })?;
        let action_button = row.get_by_role(AriaRole::Button, None).nth(2);
        // Deliberately not `?` -- a hard click_center error here (confirmed live: "Element never
        // had a nonzero bounding box", from the exact same kind of mid-reflow detachment this
        // retry loop already exists to route around) should retry like any other failed
        // attempt, not abort the loop outright.
        if let Err(e) = click_center(page, &action_button).await {
            eprintln!("[lab] row action button click failed, retrying (attempt {attempt}): {e}");
            tokio::time::sleep(Duration::from_millis(500)).await;
            continue;
        }
        eprintln!("[lab] clicked row action button (attempt {attempt})");
        if wait_for_url_matching(
            page,
            &Regex::new(r"serviceDetailsLab").unwrap(),
            Duration::from_secs(3),
        )
        .await
        .is_ok()
        {
            navigated = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    if !navigated {
        return Err(anyhow!(
            "Never navigated to serviceDetailsLab after retrying the Collect Sample -> Upload click sequence. Last URL: {}",
            page.url()
        ));
    }
    Ok(())
}

// The Parameters panel starts collapsed -- confirmed live, its single toggle button's
// accessible name flips between "Parameters Click to expand test parameters" and "Parameters
// Click to collapse" depending on state, so match on the stable "Parameters" prefix rather than
// either full string.
async fn expand_lab_report_parameters(page: &Page) -> Result<()> {
    let toggle = page
        .get_by_role(
            AriaRole::Button,
            Some(GetByRoleOptions::default().name("Parameters").exact(false)),
        )
        .first();
    expect(toggle.clone())
        .with_timeout(Duration::from_secs(10))
        .to_be_visible()
        .await?;
    click_center(page, &toggle).await?;
    Ok(())
}

// Every parameter row (13 for CBC, confirmed live -- Haemoglobin, an oddly-named "NA" row that's
// apparently a real catalog entry despite the placeholder-looking name, TOTAL WBC COUNT, Total
// RBC Count, MCV, MCH, MCHC, Platelet Count, Neutrophils, Lymphocytes, Eosinophils, Monocytes,
// Basophils) has an Observed Value field sharing the exact accessible name "Observed Value".
// Unlike the medicine/lab-test search boxes elsewhere in this suite, this name is stable and
// doesn't change once a value is typed, so every row can be filled generically by role rather
// than needing per-parameter knowledge of what a clinically real value would be -- this suite
// only needs the report to be non-empty, not medically accurate.
//
// Deliberately plain type_into per field, not type_into_verified -- confirmed live across
// several runs: type_into_verified's own input_value() re-read reliably reports a mismatch here
// even though a debug screenshot taken at the exact moment of that "failure" shows the typed
// value genuinely sitting in the field on screen (regardless of which of the 13 rows it happened
// to be that run). The real gate that matters anyway is save_all_parameters's switch per row,
// which only cares that *some* value is present (any non-empty string enables it), not that it
// exactly matches this string.
//
// Also confirmed live, separately: filling by a fixed index (0..count computed once up front)
// can silently skip a handful of rows -- a debug screenshot showed Platelet Count, Lymphocytes,
// and Monocytes still empty while every row typed before and after them held "1" -- consistent
// with this list's indices shifting under `nth(i)` partway through the batch (this is a
// Firestore-backed set, not a static one; the exact trigger wasn't pinned down further). Rescan
// for the first still-empty field and refill from scratch after every single field, rather than
// trusting a fixed index across the whole batch, so a shift after any one field can't leave a
// later one permanently skipped.
async fn fill_all_observed_values(page: &Page, value: &str) -> Result<()> {
    let observed_value_fields = page.get_by_role(
        AriaRole::Textbox,
        Some(
            GetByRoleOptions::default()
                .name("Observed Value")
                .exact(true),
        ),
    );
    for _ in 0..30 {
        let count = observed_value_fields.count().await?;
        let mut progressed = false;
        for i in 0..count as i32 {
            let field = observed_value_fields.nth(i);
            if field.input_value(None).await.unwrap_or_default().is_empty() {
                // Deliberately not `?` on the type_into error -- a hard error here (the same
                // "Element never had a nonzero bounding box" class this whole rescan loop exists
                // to route around) should just fall through to the next full rescan rather than
                // abort the batch. `progressed` is set regardless of Ok/Err so a failed attempt
                // still forces another pass instead of this loop concluding "nothing left to
                // fill" and returning early with the field still empty.
                match type_into(page, &field, value).await {
                    Ok(()) => tokio::time::sleep(Duration::from_millis(400)).await,
                    Err(e) => {
                        eprintln!(
                            "[lab] typing into an Observed Value field failed, rescanning: {e}"
                        );
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                }
                progressed = true;
                break;
            }
        }
        if !progressed {
            return Ok(());
        }
    }
    Err(anyhow!(
        "Could not fill every Observed Value field even after repeated rescans."
    ))
}

// Each parameter row's "Flag" column (confirmed live, right after the Reference Value column) is
// a High/Low/Normal radio group with accessible names "H", "L", "N" -- unset by default. This
// suite flags every parameter High rather than leaving the flag unset, matching real usage where
// a reported value is marked against its reference range.
//
// Confirmed live via direct DOM inspection: the name "H" lives on the *group* wrapping each
// radio ("group \"H\": - radio"), not on the radio element itself -- the same shape as the
// Print Receipt "Yes"/"No" controls elsewhere in this suite, which are likewise clicked via
// their AriaRole::Group, not AriaRole::Radio. get_by_role(Radio, name="H") therefore matched
// zero elements: the previous version of this function looked for radios named "H" directly,
// found none, and its own `all_checked` (initialized `true`, never falsified by an empty loop)
// made that read as "already all checked" and returned Ok(()) immediately -- a false, silent
// success that never clicked anything at all. Click the *group* (which is what's actually
// clickable and hit-tested) while still reading `is_checked` off the nested radio it wraps
// (that's where the real checked state lives) to verify the click landed.
//
// Must run before save_all_parameters, not after: confirmed live that the Flag radio, like the
// Observed Value field, is only local/ephemeral state until that row's Save switch is toggled --
// toggling it is what actually commits the row (see save_all_parameters's own comment on this).
// Setting the flag *after* the switch is already on is a no-op (re-clicking a checked switch
// would just turn it back off, not re-commit with the new flag), confirmed live by reopening a
// completed report and finding every switch checked but every Flag radio back to unset. Verify
// every "H" radio actually ended up checked afterwards and retry rather than trusting the click
// alone, the same defensive shape as save_all_parameters, since this section is confirmed live
// to reflow/rebuild around the same time.
async fn flag_all_parameters_high(page: &Page) -> Result<()> {
    for pass in 1..=5 {
        let high_groups = page.get_by_role(
            AriaRole::Group,
            Some(GetByRoleOptions::default().name("H").exact(true)),
        );
        let count = high_groups.count().await?;
        if count == 0 {
            eprintln!("[lab] no \"H\" flag controls found yet, retrying (pass {pass})");
            tokio::time::sleep(Duration::from_millis(500)).await;
            continue;
        }
        let mut all_checked = true;
        for i in 0..count as i32 {
            let group = high_groups.nth(i);
            let radio = group.get_by_role(AriaRole::Radio, None).first();
            if radio.is_checked().await.unwrap_or(false) {
                continue;
            }
            all_checked = false;
            // Deliberately not `?` -- a hard click_center error here should just leave this one
            // flag unset for now and let the checked-state verification below trigger another
            // pass, not abort flag_all_parameters_high outright.
            if let Err(e) = click_center(page, &group).await {
                eprintln!(
                    "[lab] setting a parameter's High flag failed, will retry next pass: {e}"
                );
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        if all_checked {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        eprintln!("[lab] not every parameter's High flag is checked yet, retrying (pass {pass})");
    }
    Err(anyhow!(
        "Could not get every parameter's High flag into the checked state after repeated retries."
    ))
}

// Each parameter row's rightmost column (headed "Save") is a switch, disabled until that row's
// Observed Value is filled in -- confirmed live this switch, not the Observed Value field
// itself, is what actually marks a parameter as reported: filling in every Observed Value alone
// still left the whole test "pending" (a "Finish Task?" confirmation reported "1 lab tests
// pending, and the report has not been uploaded yet" even with all 13 fields correctly filled).
// Confirmed live: toggling even one switch changes the page's bottom action buttons from
// "Finish Task"/"Cancel Task" to "Print Report"/"Complete Report"/"Cancel Task" -- a
// fundamentally different, safer completion path (see complete_lab_report) that this suite
// always wants, so every switch needs to be toggled on, not just one.
//
// Skips (rather than hard-failing on) any switch still disabled at click time -- confirmed live
// clicking one throws the same opaque "Element never had a nonzero bounding box" this suite has
// hit elsewhere for unrelated reasons, which would otherwise mask the real problem: a disabled
// switch here means fill_all_observed_values left that row's Observed Value empty.
//
// Confirmed live: toggling all 13 in one quick, undelayed pass can leave every single one back
// off by the time of a later check, with no error raised along the way -- consistent with this
// section reflowing/rebuilding right after the toggling (the same kind of rebuild
// fill_all_observed_values already has to work around for the Observed Value fields
// themselves), which apparently resets this ephemeral switch UI state even though it doesn't
// affect the already-committed Observed Value text. Verify every switch actually ended up
// checked afterwards and retry (from scratch, since which ones stuck can vary) rather than
// trusting the click alone; bounded to a handful of passes since each pass is cheap relative to
// how long this section takes to fully settle.
async fn save_all_parameters(page: &Page) -> Result<()> {
    for pass in 1..=5 {
        let switches = page.get_by_role(AriaRole::Switch, None);
        let count = switches.count().await?;
        let mut skipped = 0;
        for i in 0..count as i32 {
            let switch = switches.nth(i);
            if switch.is_checked().await.unwrap_or(false) {
                continue;
            }
            if switch.is_disabled().await.unwrap_or(false) {
                skipped += 1;
                continue;
            }
            // Deliberately not `?` -- a hard click_center error here should just leave this one
            // switch off for now and let the checked-state verification below trigger another
            // pass, not abort save_all_parameters outright.
            if let Err(e) = click_center(page, &switch).await {
                eprintln!("[lab] toggling a parameter switch failed, will retry next pass: {e}");
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;

        let switches = page.get_by_role(AriaRole::Switch, None);
        let count = switches.count().await?;
        let mut all_checked = true;
        for i in 0..count as i32 {
            if !switches.nth(i).is_checked().await.unwrap_or(false) {
                all_checked = false;
                break;
            }
        }
        if all_checked && skipped == 0 {
            return Ok(());
        }
        eprintln!("[lab] not every parameter switch is checked yet, retrying (pass {pass})");
    }
    Err(anyhow!(
        "Could not get every parameter switch into the checked state after repeated retries."
    ))
}

// Confirmed live: once every parameter's switch has been toggled on (see save_all_parameters),
// the bottom action buttons change from "Finish Task"/"Cancel Task" to "Print Report"/"Complete
// Report"/"Cancel Task", and clicking "Complete Report" finishes the task directly with no
// confirmation dialog at all -- unlike the "Finish Task" flow reachable when parameters are left
// unfilled, which (confirmed live) can surface a completely unrelated "Cancel this service?
// ...refund the payment?" prompt instead of completing. Always reaching this "Complete Report"
// button rather than "Finish Task" is exactly why save_all_parameters toggles every switch
// first -- it's what keeps this suite off that refund path entirely, rather than needing to
// detect and decline it defensively.
// Takes the Summary field's intended text too, not just clicking Complete Report -- confirmed
// live: click_center's own mouse click lands at coordinates read moments earlier from a
// "stable" bounding box, but the page can still scroll slightly between that read and the
// actual click landing (e.g. while nearby switches are still settling), sending the click into
// whatever row happens to now sit at those same coordinates instead. Reproduced live: this sent
// Summary's typed text into a parameter row's Units field instead, leaving the real Summary
// field empty -- Complete Report then surfaced a "Please provide details in the report summary
// field" alert instead of finishing, which this suite would otherwise misread as just another
// unstable-button click to retry forever. Handling both the alert and Summary itself inside this
// same retry loop is what makes each attempt self-healing rather than repeating the same
// mistake.
//
// Locates the Summary field positionally (near its "Summary*" label), re-resolved fresh on
// every attempt, rather than taking a Locator built once from its placeholder text -- confirmed
// live that a placeholder-derived accessible name (the same instability already known for other
// fields throughout this suite) stops matching the instant Summary actually holds text, so a
// Locator captured before the first successful type_into finds nothing at all on any later
// attempt, failing with "Element not found" rather than anything this loop's usual
// bounding-box-class error handling was written to catch.
async fn complete_lab_report(page: &Page, summary: &str) -> Result<()> {
    let complete_button = page
        .get_by_role(
            AriaRole::Button,
            Some(
                GetByRoleOptions::default()
                    .name("Complete Report")
                    .exact(true),
            ),
        )
        .first();
    expect(complete_button.clone())
        .with_timeout(Duration::from_secs(10))
        .to_be_visible()
        .await?;

    let alert_ok = page
        .get_by_role(
            AriaRole::Button,
            Some(GetByRoleOptions::default().name("Ok").exact(true)),
        )
        .first();
    let summary_label = Regex::new(r"(?i)^Summary\*$").unwrap();
    let start_url = page.url();
    let mut navigated = false;
    for attempt in 1..=5 {
        // Confirmed live: a prior attempt's Complete Report click can genuinely succeed but
        // navigate slower than this loop's own post-click detection window below (more so with
        // extra parameter rows/flags on the page adding to the submit payload), so the loop can
        // reach a next attempt against a page that has *already* navigated away. Check for that
        // first and treat it as success immediately, before touching anything on the (possibly
        // gone) old page.
        if page.url() != start_url {
            navigated = true;
            break;
        }
        // Dismiss a validation alert left over from the previous attempt, if any, and make sure
        // Summary genuinely holds the intended text before trying again -- re-typing
        // unconditionally rather than checking first, since a stray click elsewhere wouldn't
        // necessarily leave Summary itself looking any different from a successful fill.
        //
        // Wrapped as one fallible unit, rather than letting any of these `?`s propagate
        // straight out: confirmed live a narrow race remains even with the navigation check
        // above it -- the page can still navigate away *between* that check and one of these
        // actions landing. Treating any error here as "maybe we navigated mid-attempt" and
        // checking the URL before deciding whether to retry or accept success is what actually
        // closes that race.
        let prep_and_refill = async {
            if alert_ok.is_visible().await.unwrap_or(false) {
                eprintln!("[lab] dismissing validation alert before retrying (attempt {attempt})");
                click_center(page, &alert_ok).await?;
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            let summary_input = textbox_near_label(page, &summary_label).await?;
            summary_input.scroll_into_view_if_needed().await?;
            tokio::time::sleep(Duration::from_millis(300)).await;
            // Clear first so a retry (summary already correct, some later step just failed)
            // doesn't duplicate the text instead of leaving it as-is.
            click_center(page, &summary_input).await?;
            page.keyboard().press("Control+A", None).await?;
            page.keyboard().press("Backspace", None).await?;
            type_into(page, &summary_input, summary).await
        };
        if let Err(e) = prep_and_refill.await {
            if page.url() != start_url {
                eprintln!(
                    "[lab] Summary refill failed because the page had already navigated away -- treating as success: {e}"
                );
                navigated = true;
                break;
            }
            eprintln!("[lab] retyping Summary failed, retrying (attempt {attempt}): {e}");
            continue;
        }

        tokio::time::sleep(Duration::from_millis(800)).await;
        let complete_button = page
            .get_by_role(
                AriaRole::Button,
                Some(
                    GetByRoleOptions::default()
                        .name("Complete Report")
                        .exact(true),
                ),
            )
            .first();
        // Deliberately not `?` here -- this whole loop exists to retry past exactly the kind of
        // hard error click_center can throw (confirmed live: "Element never had a nonzero
        // bounding box" on the very first attempt, from this button's position still settling).
        // Propagating that immediately would abort on attempt 1 and defeat the retry entirely,
        // the same class of bug already found and fixed in consultation.rs's add_medicine.
        if let Err(e) = click_center(page, &complete_button).await {
            eprintln!("[lab] Complete Report click failed, retrying (attempt {attempt}): {e}");
            continue;
        }
        eprintln!("[lab] clicked Complete Report (attempt {attempt})");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline {
            if page.url() != start_url {
                navigated = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if navigated {
            break;
        }
    }
    if !navigated {
        return Err(anyhow!(
            "Never navigated away after retrying the Complete Report click. Last URL: {}",
            page.url()
        ));
    }
    Ok(())
}

// Opens the lab task booked by book_lab_test, fills in every parameter's Observed Value and
// High flag plus the required Summary, and finishes the task. Must run right after
// book_lab_test, whose redirect back to the Laboratory dashboard is what this starts from.
pub async fn upload_lab_report(page: &Page, patient_name: &str, summary: &str) -> Result<()> {
    open_lab_report_for_patient(page, patient_name).await?;
    expand_lab_report_parameters(page).await?;
    fill_all_observed_values(page, "1").await?;
    flag_all_parameters_high(page).await?;
    save_all_parameters(page).await?;

    // Collapse the (still expanded) Parameters panel now that every row is saved and its data
    // no longer needs to stay on screen -- confirmed live that leaving all 13 rows' worth of
    // fields expanded makes the page too "busy" for complete_lab_report's own text-based lookups
    // (Summary*, the validation alert) to reliably complete within their timeout: a full run
    // failed 5/5 retry attempts with "Could not find text matching Summary*" even though the
    // label was sitting right there once the panel was collapsed. expand_lab_report_parameters
    // just toggles the one control, so calling it again here collapses what it opened earlier.
    expand_lab_report_parameters(page).await?;

    // Summary is filled inside complete_lab_report itself (and re-filled on every retry) rather
    // than once here -- see that function for why: a stray click there can otherwise misdirect
    // the typed text into a nearby row's Units field instead, and only that function's retry
    // loop is positioned to notice and recover.
    complete_lab_report(page, summary).await?;
    Ok(())
}
