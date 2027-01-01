//! What was turned on and off, when, and by what. In memory only.

use std::sync::Arc;

use limiter_model::{LogCause, LogChange, LogRow, Port};
use limiter_platform::system::local_time;

/// Most rows kept. The oldest go first.
pub const MAX_ROWS: usize = 1000;

#[derive(Default)]
pub struct ChangeLog(Arc<Vec<Arc<LogRow>>>);

impl ChangeLog {
    pub fn add(&mut self, port: Option<Port>, name: &str, change: LogChange, cause: LogCause) {
        // While the UI has the old list, this copies it, but not its rows.
        let rows = Arc::make_mut(&mut self.0);
        if rows.len() >= MAX_ROWS {
            rows.remove(0);
        }
        rows.push(Arc::new(LogRow {
            time: local_time().to_string(),
            port,
            name: name.to_owned(),
            change,
            cause,
        }));
    }

    pub fn clear(&mut self) {
        self.0 = Arc::default();
    }

    pub fn rows(&self) -> Arc<Vec<Arc<LogRow>>> {
        self.0.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_stays_bounded_and_can_be_cleared() {
        let mut log = ChangeLog::default();
        for i in 0..MAX_ROWS + 5 {
            log.add(None, &i.to_string(), LogChange::On, LogCause::Key);
        }
        let rows = log.rows();
        assert_eq!(rows.len(), MAX_ROWS);
        assert_eq!(rows[0].name, "5");
        log.add(None, "new", LogChange::On, LogCause::Key);
        assert!(Arc::ptr_eq(&rows[1], &log.rows()[0]), "rows are not copied");
        log.clear();
        assert!(log.rows().is_empty());
        assert_eq!(rows.len(), MAX_ROWS, "an older snapshot stays as it was");
    }
}
