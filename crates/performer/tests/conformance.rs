//! The reference performer passes the Performer conformance suite.

use focusscore_performer::Synth;

focusscore_testkit::performer_conformance_tests!(Synth::new);
