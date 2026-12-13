//! The tenant of a request that may create it, provisioned only once the
//! request is admitted.
//!
//! A creating request naming a tenant the registry holds no row for is first
//! judged by an admission that reaches no store, the binding's unprovisioned
//! admission; a refusal is answered as it is and no database is built. Only an
//! admitted request provisions the tenant, and is then served by the tenant's
//! own services exactly as a request to a tenant that exists, its admission
//! included. A tenant that is already known, established, provisional or with
//! a runtime held open, is served at once, with no second judgement.

use crate::{addressed_uri::addressed_uri, classification::classify_tenancy_error, tenant::TenantHeader, tenant_state::TenantServicesResolver};
use andromeda_http_response::{problem_response::ProblemResponse, tenant_state_rejection::TenantStateRejection};
use andromeda_tenancy::{creation_policy::TenantCreationPolicy, error::TenancyError, tenant_ref::TenantRef};
use axum::{
    extract::FromRequestParts,
    http::{Uri, request::Parts},
};
use futures::future::BoxFuture;
use std::sync::Arc;

/// Route services that judge a creating request by an admission of their own.
pub trait CreationAdmission: Send + Sync + 'static {
    /// What the binding's creating routes judge a request with before they
    /// read or write the tenant's store.
    type Admission: Send + Sync + 'static;

    /// The tenant's own admission.
    fn admission(&self) -> &Self::Admission;
}

/// Resolves the tenant of a request that may create it, for a binding whose
/// routes create resources.
pub trait CreatingTenantServicesResolver<T: CreationAdmission>: TenantServicesResolver<T> {
    /// The services of a tenant that is already known: one with a runtime
    /// held open, the unnamed default, or one holding any registry row,
    /// resolved as a creating request resolves it. `None` when the registry
    /// holds no row for a named tenant, in which case nothing is provisioned.
    fn resolve_registered<'a>(&'a self, tenant: &'a TenantRef) -> BoxFuture<'a, Result<Option<Arc<T>>, TenancyError>>;

    /// The admission a request naming a tenant not registered yet is judged
    /// by: built from the same configuration as a tenant's own, with no store
    /// behind it, so it judges every request as a new tenant's own admission
    /// would.
    fn unprovisioned_admission(&self) -> &T::Admission;
}

/// A named tenant the registry held no row for, with what provisions it once
/// the request is admitted.
pub(crate) struct UnregisteredTenant<T: CreationAdmission> {
    /// The binding's resolver, which provisions the tenant.
    resolver: Arc<dyn CreatingTenantServicesResolver<T>>,
    /// The tenant the request names.
    tenant: TenantRef,
    /// The request URI, the `instance` of a provisioning failure.
    instance: Uri,
}

impl<T: CreationAdmission> UnregisteredTenant<T> {
    /// Judge the request with `admit` over the unprovisioned admission and,
    /// once it is admitted, provision the tenant and return its services.
    ///
    /// # Errors
    ///
    /// Returns the refusal `admit` answers, and the classified failure of
    /// provisioning the tenant.
    pub(crate) async fn admitted<E: From<ProblemResponse>>(self, admit: impl AsyncFnOnce(&T::Admission) -> Result<(), E>) -> Result<Arc<T>, E> {
        admit(self.resolver.unprovisioned_admission()).await?;
        self.resolver
            .resolve(&self.tenant, TenantCreationPolicy::CreateOnDemand)
            .await
            .map_err(|error| E::from(ProblemResponse::classified(classify_tenancy_error(&error), self.instance)))
    }
}

/// What resolving a creating request's tenant found: the services `R` of a
/// tenant already known, or a tenant still to be provisioned.
pub(crate) enum CreatingResolution<R, T: CreationAdmission> {
    /// The tenant is known and served as it is.
    Registered(R),
    /// The registry holds no row for the tenant.
    Unregistered(UnregisteredTenant<T>),
}

/// Resolve the tenant `tenant` a creating request names, through `resolver`.
///
/// # Errors
///
/// Returns the classified failure of the registry read, or the refusal of a
/// named tenant on a deployment that serves only the unnamed default.
pub(crate) async fn resolve_creating<T: CreationAdmission>(
    resolver: &Arc<dyn CreatingTenantServicesResolver<T>>,
    tenant: TenantRef,
    instance: Uri,
) -> Result<CreatingResolution<Arc<T>, T>, TenantStateRejection> {
    match resolver.resolve_registered(&tenant).await {
        Ok(Some(services)) => Ok(CreatingResolution::Registered(services)),
        Ok(None) => Ok(CreatingResolution::Unregistered(UnregisteredTenant {
            resolver: Arc::clone(resolver),
            tenant,
            instance,
        })),
        Err(error) => Err(TenantStateRejection::Resolution(ProblemResponse::classified(
            classify_tenancy_error(&error),
            instance,
        ))),
    }
}

/// The tenant of a request that may create it, with the binding's services.
pub struct CreatingTenantState<T: CreationAdmission>(CreatingResolution<Arc<T>, T>);

impl<T: CreationAdmission> CreatingTenantState<T> {
    /// The tenant's services, once the request is admitted.
    ///
    /// A known tenant is served at once and `admit` is not run: the handler
    /// judges the request with the tenant's own admission as it serves it. A
    /// tenant the registry holds no row for is judged by `admit` over the
    /// unprovisioned admission first, and provisioned only when admitted.
    ///
    /// # Errors
    ///
    /// Returns the refusal `admit` answers, with no tenant provisioned, and
    /// the classified failure of provisioning the tenant.
    pub async fn admitted<E: From<ProblemResponse>>(self, admit: impl AsyncFnOnce(&T::Admission) -> Result<(), E>) -> Result<Arc<T>, E> {
        match self.0 {
            CreatingResolution::Registered(services) => Ok(services),
            CreatingResolution::Unregistered(tenant) => tenant.admitted(admit).await,
        }
    }
}

impl<T: CreationAdmission> FromRequestParts<Arc<dyn CreatingTenantServicesResolver<T>>> for CreatingTenantState<T> {
    type Rejection = TenantStateRejection;

    async fn from_request_parts(parts: &mut Parts, state: &Arc<dyn CreatingTenantServicesResolver<T>>) -> Result<Self, Self::Rejection> {
        let tenant = TenantHeader::from_request_parts(parts, state).await.map_err(TenantStateRejection::Extraction)?;
        let tenant = TenantRef::from_header(tenant.into_inner());
        resolve_creating(state, tenant, addressed_uri(parts)).await.map(CreatingTenantState)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::{
        creating_tenant::{CreatingTenantServicesResolver, CreatingTenantState, CreationAdmission},
        tenant_state::TenantServicesResolver,
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_failure_classification::classified_report::ClassifiedReport;
    use andromeda_http_response::problem_response::ProblemResponse;
    use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
    use andromeda_tenancy::{creation_policy::TenantCreationPolicy, error::TenancyError, tenant_ref::TenantRef};
    use axum::{
        extract::FromRequestParts,
        http::{Request, Uri, request::Parts},
    };
    use futures::future::BoxFuture;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    /// The admission a fake tenant is judged by, naming whose it is.
    #[derive(Debug, PartialEq, Eq)]
    pub(crate) enum FakeAdmission {
        /// The tenant's own.
        Own,
        /// The broker-wide one for tenants not provisioned yet.
        Unprovisioned,
    }

    /// The services a fake tenant is served with.
    pub(crate) struct FakeServices {
        /// The tenant's own admission.
        pub(crate) admission: FakeAdmission,
        /// The tenant's live branch.
        pub(crate) live_target: ContextTarget,
    }

    impl CreationAdmission for FakeServices {
        type Admission = FakeAdmission;

        fn admission(&self) -> &FakeAdmission {
            &self.admission
        }
    }

    /// A resolver over one tenant, registered or not, counting provisionings.
    pub(crate) struct FakeResolver {
        /// Whether the registry holds the tenant.
        pub(crate) registered: bool,
        /// How many times a creating resolution provisioned it.
        pub(crate) provisioned: AtomicUsize,
        /// The admission of tenants not provisioned yet.
        pub(crate) unprovisioned: FakeAdmission,
    }

    impl FakeResolver {
        /// A resolver whose tenant the registry holds when `registered`.
        pub(crate) const fn new(registered: bool) -> FakeResolver {
            FakeResolver {
                registered,
                provisioned: AtomicUsize::new(0),
                unprovisioned: FakeAdmission::Unprovisioned,
            }
        }
    }

    fn services() -> Arc<FakeServices> {
        Arc::new(FakeServices {
            admission: FakeAdmission::Own,
            live_target: ContextTarget::Live,
        })
    }

    impl TenantServicesResolver<FakeServices> for FakeResolver {
        fn resolve<'a>(&'a self, tenant: &'a TenantRef, creation_policy: TenantCreationPolicy) -> BoxFuture<'a, Result<Arc<FakeServices>, TenancyError>> {
            Box::pin(async move {
                match (creation_policy, self.registered, tenant) {
                    (TenantCreationPolicy::CreateOnDemand, _, _) => {
                        self.provisioned.fetch_add(1, Ordering::SeqCst);
                        Ok(services())
                    }
                    (TenantCreationPolicy::MustExist, true, _) | (TenantCreationPolicy::MustExist, false, TenantRef::UnnamedDefault) => Ok(services()),
                    (TenantCreationPolicy::MustExist, false, TenantRef::Named(name)) => Err(TenancyError::UnknownTenant { name: name.clone() }),
                }
            })
        }
    }

    impl CreatingTenantServicesResolver<FakeServices> for FakeResolver {
        fn resolve_registered<'a>(&'a self, _tenant: &'a TenantRef) -> BoxFuture<'a, Result<Option<Arc<FakeServices>>, TenancyError>> {
            Box::pin(async move { Ok(self.registered.then(services)) })
        }

        fn unprovisioned_admission(&self) -> &FakeAdmission {
            &self.unprovisioned
        }
    }

    /// The parts of a creating request naming the tenant `acme`, with the
    /// headers `extra` beside it.
    pub(crate) fn request_parts(extra: &[(&'static str, &'static str)]) -> Parts {
        let mut builder = Request::builder().method("POST").uri("/ngsi-ld/v1/entities").header("NGSILD-Tenant", "acme");
        for (name, value) in extra {
            builder = builder.header(*name, *value);
        }
        builder.body(()).expect("a valid request").into_parts().0
    }

    /// The refusal a dry run answers with.
    pub(crate) fn refusal() -> ProblemResponse {
        ProblemResponse::classified(
            ClassifiedReport::public(NgsiLdErrorType::BadRequestData, "the body is refused"),
            Uri::from_static("/ngsi-ld/v1/entities"),
        )
    }

    async fn extracted(resolver: &Arc<FakeResolver>) -> CreatingTenantState<FakeServices> {
        let state: Arc<dyn CreatingTenantServicesResolver<FakeServices>> = Arc::clone(resolver) as Arc<dyn CreatingTenantServicesResolver<FakeServices>>;
        let Ok(tenant) = CreatingTenantState::from_request_parts(&mut request_parts(&[]), &state).await else {
            panic!("the creating tenant is extracted");
        };
        tenant
    }

    #[tokio::test]
    async fn an_unregistered_tenant_whose_dry_run_refuses_answers_the_refusal_and_is_never_provisioned() {
        let resolver = Arc::new(FakeResolver::new(false));
        let judged = AtomicUsize::new(0);

        let outcome = extracted(&resolver)
            .await
            .admitted(async |admission: &FakeAdmission| {
                assert_eq!(*admission, FakeAdmission::Unprovisioned);
                judged.fetch_add(1, Ordering::SeqCst);
                Err::<(), ProblemResponse>(refusal())
            })
            .await;

        let Err(problem) = outcome else {
            panic!("the refusal is answered");
        };
        pretty_assertions::assert_eq!(problem.problem().error_type(), NgsiLdErrorType::BadRequestData);
        pretty_assertions::assert_eq!(judged.load(Ordering::SeqCst), 1);
        pretty_assertions::assert_eq!(resolver.provisioned.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn an_unregistered_tenant_whose_dry_run_admits_is_provisioned_exactly_once() {
        let resolver = Arc::new(FakeResolver::new(false));

        let services = extracted(&resolver)
            .await
            .admitted(async |_admission: &FakeAdmission| Ok::<(), ProblemResponse>(()))
            .await
            .unwrap_or_else(|_| panic!("the admitted request is served"));

        pretty_assertions::assert_eq!(services.admission, FakeAdmission::Own);
        pretty_assertions::assert_eq!(resolver.provisioned.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_registered_tenant_is_served_without_the_dry_run() {
        let resolver = Arc::new(FakeResolver::new(true));
        let judged = AtomicUsize::new(0);

        let services = extracted(&resolver)
            .await
            .admitted(async |_admission: &FakeAdmission| {
                judged.fetch_add(1, Ordering::SeqCst);
                Err::<(), ProblemResponse>(refusal())
            })
            .await
            .unwrap_or_else(|_| panic!("a registered tenant is served"));

        pretty_assertions::assert_eq!(services.admission, FakeAdmission::Own);
        pretty_assertions::assert_eq!(judged.load(Ordering::SeqCst), 0);
        pretty_assertions::assert_eq!(resolver.provisioned.load(Ordering::SeqCst), 0);
    }
}
