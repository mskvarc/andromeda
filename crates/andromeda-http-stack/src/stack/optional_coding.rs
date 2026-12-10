//! An optional content-coding layer in a stack applied as one.
//!
//! An optional layer in a stack answers with one response type whether it is
//! present or not, which a coding layer does not: compression answers a
//! `CompressionBody`, request decompression a boxed body, and the stack
//! without either answers the inner body. Each branch marks its body as one
//! side of an `Either` body, so both answer one type without boxing the body
//! once more.

use http_body_util::Either as EitherBody;
use tower::{layer::util::Stack, util::Either};
use tower_http::map_response_body::MapResponseBodyLayer;

/// The coding layer `L` with its response body marked as the left side, or
/// no layer with the inner response body marked as the right side.
pub(crate) type OptionalCoding<L, Coded, Uncoded> =
    Either<Stack<L, MapResponseBodyLayer<fn(Coded) -> EitherBody<Coded, Uncoded>>>, MapResponseBodyLayer<fn(Uncoded) -> EitherBody<Coded, Uncoded>>>;

/// `layer` when present, else no layer, each answering one body type.
pub(crate) fn optional_coding<L, Coded, Uncoded>(layer: Option<L>) -> OptionalCoding<L, Coded, Uncoded> {
    match layer {
        Some(layer) => Either::Left(Stack::new(
            layer,
            MapResponseBodyLayer::new(EitherBody::Left as fn(Coded) -> EitherBody<Coded, Uncoded>),
        )),
        None => Either::Right(MapResponseBodyLayer::new(EitherBody::Right as fn(Uncoded) -> EitherBody<Coded, Uncoded>)),
    }
}
