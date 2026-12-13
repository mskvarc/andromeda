//! The tenant and context branch of a scoped request that may create its
//! tenant, provisioned only once the request is admitted.

use crate::{
    context_target::{ContextTargetProvider, ExistingTargetedTenantState, resolve_existing, targeted_request},
    creating_tenant::{CreatingResolution, CreatingTenantServicesResolver, CreationAdmission, resolve_creating},
};
use andromeda_http_response::{problem_response::ProblemResponse, tenant_state_rejection::TenantStateRejection};
use axum::{extract::FromRequestParts, http::request};
use std::sync::Arc;

/// The tenant of a scoped request that may create it, with the binding's
/// services and the branch the request targets.
pub struct CreatingTargetedTenantState<T: CreationAdmission>(CreatingResolution<ExistingTargetedTenantState<Arc<T>>, T>);

impl<T: CreationAdmission + ContextTargetProvider> CreatingTargetedTenantState<T> {
    /// The tenant's services and targeted branch, once the request is
    /// admitted.
    ///
    /// A known tenant is served at once and `admit` is not run. A tenant the
    /// registry holds no row for is judged by `admit` over the unprovisioned
    /// admission first, provisioned only when admitted, and targeted at its
    /// live branch.
    ///
    /// # Errors
    ///
    /// Returns the refusal `admit` answers, with no tenant provisioned, and
    /// the classified failure of provisioning the tenant.
    pub async fn admitted<E: From<ProblemResponse>>(
        self,
        admit: impl AsyncFnOnce(&T::Admission) -> Result<(), E>,
    ) -> Result<ExistingTargetedTenantState<Arc<T>>, E> {
        match self.0 {
            CreatingResolution::Registered(state) => Ok(state),
            CreatingResolution::Unregistered(tenant) => Ok(live(tenant.admitted(admit).await?)),
        }
    }
}

/// The services of a tenant targeted at its live branch.
fn live<T: ContextTargetProvider>(services: Arc<T>) -> ExistingTargetedTenantState<Arc<T>> {
    let target = services.live_target().clone();
    ExistingTargetedTenantState {
        services,
        target,
        snapshot: None,
    }
}

impl<T: CreationAdmission + ContextTargetProvider> FromRequestParts<Arc<dyn CreatingTenantServicesResolver<T>>> for CreatingTargetedTenantState<T> {
    type Rejection = TenantStateRejection;

    async fn from_request_parts(parts: &mut request::Parts, state: &Arc<dyn CreatingTenantServicesResolver<T>>) -> Result<Self, Self::Rejection> {
        let request = targeted_request(parts, state).await?;
        // A Snapshot is a branch of a tenant that exists (clause 5.5.15), so a
        // request scoped to one creates no tenant.
        if request.snapshot.is_some() {
            return resolve_existing(state, request)
                .await
                .map(|state| CreatingTargetedTenantState(CreatingResolution::Registered(state)));
        }
        let resolution = match resolve_creating(state, request.tenant, request.instance).await? {
            CreatingResolution::Registered(services) => CreatingResolution::Registered(live(services)),
            CreatingResolution::Unregistered(tenant) => CreatingResolution::Unregistered(tenant),
        };
        Ok(CreatingTargetedTenantState(resolution))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context_target::{ContextTargetProvider, ContextTargetResolutionError, SnapshotTargetResolver},
        creating_targeted_tenant::CreatingTargetedTenantState,
        creating_tenant::{
            CreatingTenantServicesResolver,
            tests::{FakeAdmission, FakeResolver, FakeServices, refusal, request_parts},
        },
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_http_response::problem_response::ProblemResponse;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
    use axum::{extract::FromRequestParts, response::IntoResponse};
    use futures::future::BoxFuture;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    /// A Snapshot resolver no test reaches.
    struct NoSnapshots;

    impl SnapshotTargetResolver for NoSnapshots {
        fn resolve<'a>(&'a self, snapshot_id: &'a Identifier) -> BoxFuture<'a, Result<ContextTarget, ContextTargetResolutionError>> {
            Box::pin(async move {
                Err(ContextTargetResolutionError::NotFound {
                    identifier: snapshot_id.clone(),
                })
            })
        }
    }

    impl ContextTargetProvider for FakeServices {
        fn live_target(&self) -> &ContextTarget {
            &self.live_target
        }

        fn snapshot_target_resolver(&self) -> &dyn SnapshotTargetResolver {
            &NoSnapshots
        }
    }

    fn state(resolver: &Arc<FakeResolver>) -> Arc<dyn CreatingTenantServicesResolver<FakeServices>> {
        Arc::clone(resolver) as Arc<dyn CreatingTenantServicesResolver<FakeServices>>
    }

    /// Clause 5.5.15: a request scoped to a Snapshot of a tenant that does not
    /// exist is refused as nonexistent, before any admission, and nothing is
    /// provisioned.
    #[tokio::test]
    async fn a_snapshot_scoped_request_to_an_unregistered_tenant_is_refused_as_nonexistent() {
        let resolver = Arc::new(FakeResolver::new(false));
        let refused =
            CreatingTargetedTenantState::from_request_parts(&mut request_parts(&[("NGSILD-Snapshot", "urn:ngsi-ld:Snapshot:1")]), &state(&resolver)).await;
        let Err(rejection) = refused else {
            panic!("the nonexistent tenant is refused");
        };
        pretty_assertions::assert_eq!(rejection.into_response().status().as_u16(), 404);
        pretty_assertions::assert_eq!(resolver.provisioned.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn an_unregistered_tenant_admitted_by_the_dry_run_is_provisioned_once_and_targets_its_live_branch() {
        let resolver = Arc::new(FakeResolver::new(false));
        let Ok(tenant) = CreatingTargetedTenantState::from_request_parts(&mut request_parts(&[]), &state(&resolver)).await else {
            panic!("the creating tenant is extracted");
        };
        let targeted = tenant
            .admitted(async |admission: &FakeAdmission| {
                pretty_assertions::assert_eq!(*admission, FakeAdmission::Unprovisioned);
                Ok::<(), ProblemResponse>(())
            })
            .await
            .unwrap_or_else(|_| panic!("the admitted request is served"));
        pretty_assertions::assert_eq!(targeted.target, ContextTarget::Live);
        assert!(targeted.snapshot.is_none());
        pretty_assertions::assert_eq!(resolver.provisioned.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn an_unregistered_tenant_refused_by_the_dry_run_is_never_provisioned() {
        let resolver = Arc::new(FakeResolver::new(false));
        let Ok(tenant) = CreatingTargetedTenantState::from_request_parts(&mut request_parts(&[]), &state(&resolver)).await else {
            panic!("the creating tenant is extracted");
        };
        let Err(problem) = tenant.admitted(async |_admission: &FakeAdmission| Err::<(), ProblemResponse>(refusal())).await else {
            panic!("the refusal is answered");
        };
        pretty_assertions::assert_eq!(problem.problem().error_type(), NgsiLdErrorType::BadRequestData);
        pretty_assertions::assert_eq!(resolver.provisioned.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_registered_tenant_is_targeted_without_the_dry_run() {
        let resolver = Arc::new(FakeResolver::new(true));
        let judged = AtomicUsize::new(0);
        let Ok(tenant) = CreatingTargetedTenantState::from_request_parts(&mut request_parts(&[]), &state(&resolver)).await else {
            panic!("the creating tenant is extracted");
        };
        let targeted = tenant
            .admitted(async |_admission: &FakeAdmission| {
                judged.fetch_add(1, Ordering::SeqCst);
                Err::<(), ProblemResponse>(refusal())
            })
            .await
            .unwrap_or_else(|_| panic!("a registered tenant is served"));
        pretty_assertions::assert_eq!(targeted.services.admission, FakeAdmission::Own);
        pretty_assertions::assert_eq!(judged.load(Ordering::SeqCst), 0);
    }
}
