use super::*;
use crate::admission_rate_limit::ADMISSION_RATE_LIMITED_CODE;
use crate::server::policy::{
    MutationPolicy, RequestRejection, TrustedOrigins, REQUEST_INTENT_HEADER,
};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};

include!("tests/http_and_routes.rs");
include!("tests/lifecycle_and_sse.rs");
include!("tests/dispatch_and_slots.rs");
include!("tests/ui_and_features.rs");
