use std::sync::LazyLock;

use prometheus_client::encoding::EncodeLabelSet;
use prometheus_client::metrics::{counter::Counter, family::Family, gauge::Gauge};

fn counter(name: &str, help: &str) -> Counter {
    let value = Counter::default();
    crate::monitoring::prometheus::register(name, help, value.clone());
    value
}

static UPLINK_HANDLED: LazyLock<Counter> = LazyLock::new(|| {
    counter(
        "mioty_uplink_handled",
        "BSSCI uplink operations handled, including duplicate receptions",
    )
});
static UPLINK_REJECTED: LazyLock<Counter> = LazyLock::new(|| {
    counter(
        "mioty_uplink_rejected",
        "BSSCI uplink operations rejected during validation or storage processing",
    )
});
static TX_BLOCKED: LazyLock<Counter> = LazyLock::new(|| {
    counter(
        "mioty_rf_tx_blocked",
        "Downlink reservation attempts blocked by the regional RF policy",
    )
});

#[derive(Clone, Hash, PartialEq, Eq, EncodeLabelSet, Debug)]
struct ConnectionLabels {
    result: &'static str,
}

#[derive(Clone, Hash, PartialEq, Eq, EncodeLabelSet, Debug)]
struct SessionEndLabels {
    reason: &'static str,
}

#[derive(Clone, Hash, PartialEq, Eq, EncodeLabelSet, Debug)]
struct DeliveryLabels {
    kind: String,
    result: &'static str,
}

static CONNECTIONS: LazyLock<Family<ConnectionLabels, Counter>> = LazyLock::new(|| {
    let value = Family::<ConnectionLabels, Counter>::default();
    crate::monitoring::prometheus::register(
        "mioty_bssci_connections",
        "Incoming BSSCI TCP connections by outcome: capacity (connection limit reached), \
         tls_failed (TLS handshake failed or timed out), rejected (connect message, gateway, \
         certificate or session ownership check failed) or accepted",
        value.clone(),
    );
    value
});
static SESSIONS_ENDED: LazyLock<Family<SessionEndLabels, Counter>> = LazyLock::new(|| {
    let value = Family::<SessionEndLabels, Counter>::default();
    crate::monitoring::prometheus::register(
        "mioty_bssci_sessions_ended",
        "Accepted Base Station sessions that ended, by reason: closed (by this server), \
         disconnected (transport lost) or error (protocol, timeout, ownership or storage failure)",
        value.clone(),
    );
    value
});
static ACTIVE_SESSIONS: LazyLock<Gauge> = LazyLock::new(|| {
    let value = Gauge::default();
    crate::monitoring::prometheus::register(
        "mioty_bssci_active_sessions",
        "Base Station sessions currently held by this server instance",
        value.clone(),
    );
    value
});
static EVENT_DELIVERY: LazyLock<Family<DeliveryLabels, Counter>> = LazyLock::new(|| {
    let value = Family::<DeliveryLabels, Counter>::default();
    crate::monitoring::prometheus::register(
        "mioty_event_delivery",
        "Outbox delivery attempts of native mioty events to the integrations, by event kind \
         and result (delivered, failed and retried, or dead and dropped)",
        value.clone(),
    );
    value
});

pub fn uplink_result(handled: bool) {
    if handled {
        UPLINK_HANDLED.inc();
    } else {
        UPLINK_REJECTED.inc();
    }
}

pub fn tx_blocked() {
    TX_BLOCKED.inc();
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Connection {
    Capacity,
    TlsFailed,
    Rejected,
    Accepted,
}

pub fn connection(result: Connection) {
    let result = match result {
        Connection::Capacity => "capacity",
        Connection::TlsFailed => "tls_failed",
        Connection::Rejected => "rejected",
        Connection::Accepted => "accepted",
    };
    CONNECTIONS
        .get_or_create(&ConnectionLabels { result })
        .inc();
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SessionEnd {
    Closed,
    Disconnected,
    Error,
}

/// Counts an active session for as long as it is alive.
pub struct ActiveSession(());

impl ActiveSession {
    pub fn start() -> Self {
        ACTIVE_SESSIONS.inc();
        ActiveSession(())
    }

    pub fn end(self, reason: SessionEnd) {
        let reason = match reason {
            SessionEnd::Closed => "closed",
            SessionEnd::Disconnected => "disconnected",
            SessionEnd::Error => "error",
        };
        SESSIONS_ENDED
            .get_or_create(&SessionEndLabels { reason })
            .inc();
        // The gauge is decremented by Drop.
    }
}

impl Drop for ActiveSession {
    fn drop(&mut self) {
        ACTIVE_SESSIONS.dec();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Delivered,
    Failed,
    Dead,
}

pub fn event_delivery(kind: &str, result: Delivery) {
    let result = match result {
        Delivery::Delivered => "delivered",
        Delivery::Failed => "failed",
        Delivery::Dead => "dead",
    };
    EVENT_DELIVERY
        .get_or_create(&DeliveryLabels {
            kind: kind.to_string(),
            result,
        })
        .inc();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exported() -> String {
        crate::monitoring::prometheus::encode_to_string().unwrap()
    }

    fn value(text: &str, series: &str) -> i64 {
        text.lines()
            .find_map(|line| line.strip_prefix(series)?.trim().parse().ok())
            .unwrap_or(0)
    }

    #[test]
    fn session_metrics_track_lifetime_and_reasons() {
        // Other tests share the registry: compare deltas, not absolute values.
        let before = exported();
        let first = ActiveSession::start();
        let second = ActiveSession::start();
        connection(Connection::Accepted);
        connection(Connection::Rejected);
        let during = exported();
        assert_eq!(
            value(&during, "mioty_bssci_active_sessions ")
                - value(&before, "mioty_bssci_active_sessions "),
            2
        );
        first.end(SessionEnd::Error);
        drop(second); // A session dropped without end() still leaves the gauge.
        event_delivery("txack", Delivery::Failed);
        let after = exported();
        assert_eq!(
            value(&after, "mioty_bssci_active_sessions "),
            value(&before, "mioty_bssci_active_sessions ")
        );
        for series in [
            "mioty_bssci_sessions_ended_total{reason=\"error\"} ",
            "mioty_bssci_connections_total{result=\"accepted\"} ",
            "mioty_bssci_connections_total{result=\"rejected\"} ",
            "mioty_event_delivery_total{kind=\"txack\",result=\"failed\"} ",
        ] {
            assert_eq!(
                value(&after, series) - value(&before, series),
                1,
                "{series}"
            );
        }
    }
}
