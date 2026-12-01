use crate::support::flutter::{
    all_text, button_matching, click_center, enable_flutter_accessibility, first_matching,
    textbox_near_label, type_into_verified,
};
use anyhow::{Result, anyhow};
use playwright_rs::protocol::locator::{AriaRole, GetByRoleOptions, Locator};
use playwright_rs::protocol::page::Page;
use regex::Regex;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct CaseTemplateDraft {
    pub name: String,
    pub content: String,
}

impl CaseTemplateDraft {
    pub fn new(name: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            content: content.into(),
        }
    }
}

pub async fn create_and_use_case_template(page: &Page, draft: &CaseTemplateDraft) -> Result<()> {
    enable_flutter_accessibility(page).await?;
    fail_if_page_level_error_is_visible(page).await?;

    open_create_case_template_form(page).await?;
    fill_case_template_form(page, draft).await?;
    save_case_template(page, &draft.name).await?;
    use_case_template(page, &draft.name).await?;

    expect_text(page, &draft.content, Duration::from_secs(20)).await?;
    Ok(())
}

async fn open_create_case_template_form(page: &Page) -> Result<()> {
    fail_if_page_level_error_is_visible(page).await?;
    click_first_button_matching(
        page,
        &[
            r"(?i)^\s*(add|create|new)\s+(case\s+)?template\s*$",
            r"(?i)^\s*(add|create|new)\s*$",
            r"(?i)^\s*\+\s*$",
        ],
        "create case template",
    )
    .await
}

async fn fail_if_page_level_error_is_visible(page: &Page) -> Result<()> {
    let errors = [
        Regex::new(r"(?i)invalid\s+doctor")?,
        Regex::new(r"(?i)invalid\s+doc")?,
        Regex::new(r"(?i)invalid\s+config")?,
        Regex::new(r"(?i)^error\b")?,
    ];
    for pattern in errors {
        if let Some(found) = first_matching(&all_text(page), &pattern).await? {
            let aria_label = found
    .get_attribute("aria-label")
    .await
    .ok()
    .flatten()
    .filter(|value| !value.is_empty());

let message = match aria_label {
    Some(value) => value,
    None => found.inner_text().await.unwrap_or_default(),
};

write_debug_screenshot(page, "case-template-page-error").await;
return Err(anyhow!(
    "Case template page reported an error before the form loaded: {message}"
));
        }
    }
    Ok(())
}

async fn fill_case_template_form(page: &Page, draft: &CaseTemplateDraft) -> Result<()> {
    let name_field = first_textbox_near_any_label(
        page,
        &[
            r"(?i)template\s*name",
            r"(?i)case\s*template\s*name",
            r"(?i)^name$",
            r"(?i)^title$",
        ],
    )
    .await?
    .unwrap_or(page.get_by_role(AriaRole::Textbox, None).first());
    type_into_verified(page, &name_field, &draft.name).await?;

    let content_field = first_textbox_near_any_label(
        page,
        &[
            r"(?i)template\s*(content|text|body|description)",
            r"(?i)(case|clinical)\s*(note|details|summary)",
            r"(?i)(symptoms|complaints|diagnosis|treatment|plan)",
            r"(?i)^description$",
        ],
    )
    .await?
    .unwrap_or_else(|| page.get_by_role(AriaRole::Textbox, None).nth(1));
    type_into_verified(page, &content_field, &draft.content).await?;
    Ok(())
}

async fn save_case_template(page: &Page, template_name: &str) -> Result<()> {
    click_first_button_matching(
        page,
        &[
            r"(?i)^\s*(save|submit|create|add)\s*$",
            r"(?i)^\s*(save|create|add)\s+(case\s+)?template\s*$",
        ],
        "save case template",
    )
    .await?;

    expect_text(page, template_name, Duration::from_secs(25)).await?;
    Ok(())
}

async fn use_case_template(page: &Page, template_name: &str) -> Result<()> {
    search_for_template_if_search_is_available(page, template_name).await?;

    let template_label = expect_text(page, template_name, Duration::from_secs(20)).await?;
    if click_row_action_for_template(page, &template_label)
        .await
        .is_err()
    {
        click_center(page, &template_label).await?;
        tokio::time::sleep(Duration::from_millis(600)).await;
    }

    click_first_button_matching(
        page,
        &[
            r"(?i)^\s*(use|apply|select|insert)\s*$",
            r"(?i)^\s*(use|apply|select|insert)\s+(case\s+)?template\s*$",
        ],
        "use case template",
    )
    .await
}

async fn search_for_template_if_search_is_available(
    page: &Page,
    template_name: &str,
) -> Result<()> {
    let search = page
        .get_by_role(
            AriaRole::Textbox,
            Some(GetByRoleOptions::default().name("Search").exact(false)),
        )
        .first();
    if search.count().await.unwrap_or(0) > 0 {
        if type_into_verified(page, &search, template_name)
            .await
            .is_ok()
        {
            tokio::time::sleep(Duration::from_millis(600)).await;
        }
    }
    Ok(())
}

async fn click_row_action_for_template(page: &Page, template_label: &Locator) -> Result<()> {
    let label_box = template_label
        .bounding_box()
        .await?
        .ok_or_else(|| anyhow!("Could not read template label bounding box."))?;
    let buttons = page.get_by_role(AriaRole::Button, None);
    let count = buttons.count().await?;
    let mut best: Option<(i32, f64)> = None;
    for i in 0..count as i32 {
        let Some(box_) = buttons.nth(i).bounding_box().await? else {
            continue;
        };
        let vertical_gap = (box_.y - label_box.y).abs();
        if vertical_gap > 50.0 || box_.x < label_box.x + label_box.width {
            continue;
        }
        let distance = vertical_gap + (box_.x - (label_box.x + label_box.width));
        if best.map_or(true, |(_, existing)| distance < existing) {
            best = Some((i, distance));
        }
    }
    let (index, _) = best.ok_or_else(|| anyhow!("No row action found for template."))?;
    click_center(page, &buttons.nth(index)).await
}

async fn click_first_button_matching(page: &Page, patterns: &[&str], purpose: &str) -> Result<()> {
    for raw_pattern in patterns {
        let pattern = Regex::new(raw_pattern)?;
        if let Ok(button) = button_matching(page, &pattern).await {
            click_center(page, &button).await?;
            tokio::time::sleep(Duration::from_millis(600)).await;
            return Ok(());
        }
    }
    write_debug_screenshot(page, purpose).await;
    Err(anyhow!("Could not find a button to {purpose}."))
}

async fn first_textbox_near_any_label(page: &Page, patterns: &[&str]) -> Result<Option<Locator>> {
    for raw_pattern in patterns {
        let pattern = Regex::new(raw_pattern)?;
        if let Ok(textbox) = textbox_near_label(page, &pattern).await {
            return Ok(Some(textbox));
        }
    }
    Ok(None)
}

async fn expect_text(page: &Page, text: &str, timeout: Duration) -> Result<Locator> {
    let pattern = Regex::new(&format!(r"(?i){}", regex::escape(text)))?;
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Some(found) = first_matching(&all_text(page), &pattern).await? {
            return Ok(found);
        }
        if tokio::time::Instant::now() >= deadline {
            write_debug_screenshot(page, "case-template-missing-text").await;
            return Err(anyhow!("Could not find text matching {pattern}."));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn write_debug_screenshot(page: &Page, name: &str) {
    if let Ok(bytes) = page.screenshot(None).await {
        let filename = format!("/tmp/{name}.png").replace(' ', "-");
        let _ = std::fs::write(&filename, bytes);
        eprintln!("[doctor-consultation] wrote debug screenshot: {filename}");
    }
    if let Ok(summary) = visible_semantics_summary(page).await {
        eprintln!("[doctor-consultation] visible semantics near failure:\n{summary}");
    }
}

async fn visible_semantics_summary(page: &Page) -> Result<String> {
    let script = r#"
        () => Array.from(document.querySelectorAll('flt-semantics'))
            .map((el) => {
                const rect = el.getBoundingClientRect();
                const label = el.getAttribute('aria-label') || el.innerText || '';
                const role = el.getAttribute('role') || '';
                return { role, label, x: rect.x, y: rect.y, w: rect.width, h: rect.height };
            })
            .filter((item) => item.label.trim() || item.role)
            .slice(0, 80)
            .map((item) => `${item.role || '-'} | ${item.label.trim()} | ${Math.round(item.x)},${Math.round(item.y)} ${Math.round(item.w)}x${Math.round(item.h)}`)
            .join('\n')
    "#;
    //let summary = page.evaluate(script, None::<()>).await?;
    Ok(String::from("abc"))
}
