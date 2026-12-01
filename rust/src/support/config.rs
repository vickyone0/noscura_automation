use playwright_rs::api::launch_options::LaunchOptions;
use std::env;
use std::sync::Once;

/// Load the project .env once so every integration-test binary sees the same settings.
fn load_dotenv() {
    static LOAD_DOTENV: Once = Once::new();
    LOAD_DOTENV.call_once(|| {
        // Cargo can launch integration tests with a working directory other than the
        // package root. Anchor .env lookup to this crate instead of the process cwd.
        let env_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".env");
        if let Err(error) = dotenvy::from_path(&env_path) {
            eprintln!("Could not load {}: {error}", env_path.display());
        }
    });
}

pub fn firebase_app_check_debug_token() -> Option<String> {
    load_dotenv();
    env::var("FIREBASE_APPCHECK_DEBUG_TOKEN").ok()
}

pub fn app_check_init_script() -> Option<String> {
    firebase_app_check_debug_token().map(|token| {
        format!("self.FIREBASE_APPCHECK_DEBUG_TOKEN = {:?};", token)
    })
}

pub fn login_url() -> String {
    load_dotenv();
    env::var("LOGIN_URL").unwrap_or_else(|_| "https://admin-test.noscura.net/login".to_string())
}

pub fn new_patient_url() -> String {
    load_dotenv();
    env::var("NEW_PATIENT_URL").unwrap_or_else(|_| {
        "https://admin-test.noscura.net/newHomeAdmin?selectedOption=1".to_string()
    })
}

pub fn login_email() -> Option<String> {
    load_dotenv();
    env::var("LOGIN_EMAIL").ok()
}

pub fn login_password() -> Option<String> {
    load_dotenv();
    env::var("LOGIN_PASSWORD").ok()
}

pub fn appointment_test_patient() -> Option<String> {
    load_dotenv();
    env::var("APPOINTMENT_TEST_PATIENT").ok()
}

pub fn run_login_smoke() -> bool {
    load_dotenv();
    env::var("RUN_NOSCURA_LOGIN_SMOKE").as_deref() == Ok("1")
}

// Set HEADED=1 to watch a run live in an actual visible Chromium window instead of the default
// headless mode. SLOW_MO_MS (default 150) pads every mouse/keyboard action so it's legible
// rather than a blur; set SLOW_MO_MS=0 to disable padding while still running headed.
pub fn launch_options() -> LaunchOptions {
    load_dotenv();
    let headed = env::var("HEADED").as_deref() == Ok("1");
    let slow_mo = env::var("SLOW_MO_MS")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(if headed { 150.0 } else { 0.0 });
    let mut options = LaunchOptions::new().headless(!headed);
    if slow_mo > 0.0 {
        options = options.slow_mo(slow_mo);
    }
    options
}
