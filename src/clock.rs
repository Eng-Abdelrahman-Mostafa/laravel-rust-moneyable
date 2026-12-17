//! The time, from the application's clock when there is one (so tests can move it).

use laravel::time::Timestamp;

/// Whether the code runs inside the application.
pub(crate) fn in_app() -> bool {
    laravel::context::Context::current().is_some()
}

/// `laravel::now()` inside the application, the system clock outside.
pub(crate) fn now() -> Timestamp {
    if in_app() {
        laravel::now().timestamp()
    } else {
        Timestamp::now()
    }
}
