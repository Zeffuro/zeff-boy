use super::*;
use crate::x32::{InstructionModel, PostInstructionClockPolicy};
impl InstructionModel {
    pub(crate) fn post_instruction_video_bound_contract(&self) {
        let mut baseline = self.clone();
        baseline
            .enable_blank_video(
                BlankVideoConfig {
                    policy: BlankVideoPolicy::FunctionalSevenPlusThreeWordsNextAddress,
                    unused_main_upper: 0,
                    unused_bitmap_upper: 0,
                    unused_frame_lower: 0,
                },
                false,
            )
            .unwrap();
        let mut legacy = baseline.clone();
        legacy.video.as_mut().unwrap().elapsed = u64::MAX;
        legacy.validate_owner().unwrap();
        let before = legacy.clone();
        assert!(
            legacy
                .enable_post_instruction_clock(
                    PostInstructionClockPolicy::FunctionalPostInstructionMinimumAndGrantStalls,
                    56
                )
                .is_err()
        );
        assert_eq!(legacy, before);
        baseline
            .enable_post_instruction_clock(
                PostInstructionClockPolicy::FunctionalPostInstructionMinimumAndGrantStalls,
                56,
            )
            .unwrap();
        baseline.validate_owner().unwrap();
        let mut corrupt = baseline.clone();
        corrupt.video.as_mut().unwrap().elapsed = u64::MAX;
        assert!(corrupt.validate_owner().is_err());
        assert!(corrupt.encode_state().is_err());
        baseline.validate_owner().unwrap();
    }
}
