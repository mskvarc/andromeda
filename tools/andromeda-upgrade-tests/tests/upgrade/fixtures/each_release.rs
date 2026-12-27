//! The rehearsal of a migration a later release adds, run from the schema of
//! every sealed release a tenant can upgrade from.

/// Expands to a module named `$test` holding one `#[tokio::test]` per sealed
/// release, each awaiting the function `$test` of the invoking module with
/// that release as its only argument, so a rehearsal of a migration no sealed
/// release holds runs from every schema a deployed tenant can hold before it.
#[macro_export]
macro_rules! from_each_release {
    ($test:ident) => {
        /// The rehearsal from each sealed release's schema.
        mod $test {
            use andromeda_upgrade_tests::release_schema::SealedRelease;
            use $crate::fixtures::test_error::UpgradeTestError;

            /// The rehearsal from the schema v1.0.0 sealed.
            #[tokio::test]
            async fn from_v1_0_0() -> Result<(), UpgradeTestError> {
                super::$test(SealedRelease::V1_0_0).await
            }

            /// The rehearsal from the schema v1.1.0 sealed.
            #[tokio::test]
            async fn from_v1_1_0() -> Result<(), UpgradeTestError> {
                super::$test(SealedRelease::V1_1_0).await
            }

            /// The rehearsal from the schema v1.1.1 sealed.
            #[tokio::test]
            async fn from_v1_1_1() -> Result<(), UpgradeTestError> {
                super::$test(SealedRelease::V1_1_1).await
            }

            /// The rehearsal from the schema v1.1.2 sealed.
            #[tokio::test]
            async fn from_v1_1_2() -> Result<(), UpgradeTestError> {
                super::$test(SealedRelease::V1_1_2).await
            }
        }
    };
}

/// Expands to a module named `$test` holding one `#[tokio::test]` per sealed
/// release before v1.1.2, each awaiting the function `$test` of the invoking
/// module with that release as its only argument, so a rehearsal of a
/// migration v1.1.2 sealed runs from every schema a deployed tenant can hold
/// before it, and never from one that already holds it.
#[macro_export]
macro_rules! from_each_release_before_v1_1_2 {
    ($test:ident) => {
        /// The rehearsal from the schema of each sealed release before v1.1.2.
        mod $test {
            use andromeda_upgrade_tests::release_schema::SealedRelease;
            use $crate::fixtures::test_error::UpgradeTestError;

            /// The rehearsal from the schema v1.0.0 sealed.
            #[tokio::test]
            async fn from_v1_0_0() -> Result<(), UpgradeTestError> {
                super::$test(SealedRelease::V1_0_0).await
            }

            /// The rehearsal from the schema v1.1.0 sealed.
            #[tokio::test]
            async fn from_v1_1_0() -> Result<(), UpgradeTestError> {
                super::$test(SealedRelease::V1_1_0).await
            }

            /// The rehearsal from the schema v1.1.1 sealed.
            #[tokio::test]
            async fn from_v1_1_1() -> Result<(), UpgradeTestError> {
                super::$test(SealedRelease::V1_1_1).await
            }
        }
    };
}

/// Expands to a module named `$test` holding one `#[tokio::test]` per sealed
/// release before v1.1.1, each awaiting the function `$test` of the invoking
/// module with that release as its only argument, so a rehearsal of a
/// migration v1.1.1 sealed runs from every schema a deployed tenant can hold
/// before it, and never from one that already holds it.
#[macro_export]
macro_rules! from_each_release_before_v1_1_1 {
    ($test:ident) => {
        /// The rehearsal from the schema of each sealed release before v1.1.1.
        mod $test {
            use andromeda_upgrade_tests::release_schema::SealedRelease;
            use $crate::fixtures::test_error::UpgradeTestError;

            /// The rehearsal from the schema v1.0.0 sealed.
            #[tokio::test]
            async fn from_v1_0_0() -> Result<(), UpgradeTestError> {
                super::$test(SealedRelease::V1_0_0).await
            }

            /// The rehearsal from the schema v1.1.0 sealed.
            #[tokio::test]
            async fn from_v1_1_0() -> Result<(), UpgradeTestError> {
                super::$test(SealedRelease::V1_1_0).await
            }
        }
    };
}
