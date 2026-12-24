use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use diesel::QueryResult;
use futures_core::{TryFuture, TryStream, ready};
use futures_util::{TryFutureExt, TryStreamExt};
use pin_project_lite::pin_project;

// We use a custom future implementation here to erase some lifetimes
// that otherwise need to be specified explicitly
//
// Specifying these lifetimes results in the compiler not being
// able to look through the generic code and emit
// lifetime errors for pipelined queries. See
// https://github.com/weiznich/diesel_async/issues/249 for more context
pin_project! {
    #[repr(transparent)]
    pub struct MapOk<F: TryFutureExt, T> {
        #[pin]
        future: futures_util::future::MapOk<F, fn(F::Ok) -> T>,
    }
}

impl<F, T> Future for MapOk<F, T>
where
    F: TryFuture,
    futures_util::future::MapOk<F, fn(F::Ok) -> T>: Future<Output = Result<T, F::Error>>,
{
    type Output = Result<T, F::Error>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context) -> Poll<Self::Output> {
        self.project().future.poll(cx)
    }
}

impl<Fut: TryFutureExt, T> MapOk<Fut, T> {
    pub(crate) fn new(future: Fut, f: fn(Fut::Ok) -> T) -> Self {
        Self {
            future: future.map_ok(f),
        }
    }
}

// similar to `MapOk` above this mainly exists to hide the lifetime
pin_project! {
    #[repr(transparent)]
    pub struct AndThen<F1: TryFuture, F2> {
        #[pin]
        future: futures_util::future::AndThen<F1, F2, fn(F1::Ok) -> F2>,
    }
}

impl<Fut1, Fut2> AndThen<Fut1, Fut2>
where
    Fut1: TryFuture,
    Fut2: TryFuture<Error = Fut1::Error>,
{
    pub(crate) fn new(fut1: Fut1, f: fn(Fut1::Ok) -> Fut2) -> AndThen<Fut1, Fut2> {
        Self {
            future: fut1.and_then(f),
        }
    }
}

impl<F1, F2> Future for AndThen<F1, F2>
where
    F1: TryFuture,
    F2: TryFuture<Error = F1::Error>,
{
    type Output = Result<F2::Ok, F2::Error>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.project().future.poll(cx)
    }
}

pin_project! {
    /// Returns the first row after the query's result stream finishes.
    pub struct LoadNext<St, U> {
        stream: Option<St>,
        first: Option<U>,
    }
}

impl<St, U> LoadNext<St, U> {
    pub(crate) fn new(stream: St) -> Self {
        Self {
            stream: Some(stream),
            first: None,
        }
    }
}

impl<St, U> Future for LoadNext<St, U>
where
    St: TryStream<Ok = U, Error = diesel::result::Error> + Unpin,
{
    type Output = QueryResult<U>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let state = self.project();
        let Some(stream) = state.stream.as_mut() else {
            return Poll::Ready(Err(diesel::result::Error::NotFound));
        };

        let result = loop {
            match ready!(stream.try_poll_next_unpin(cx)) {
                Some(Ok(row)) => {
                    state.first.get_or_insert(row);
                }
                Some(Err(error)) => break Err(error),
                None => break state.first.take().ok_or(diesel::result::Error::NotFound),
            }
        };

        *state.stream = None;
        *state.first = None;
        Poll::Ready(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::pin::pin;
    use std::task::Waker;

    #[test]
    fn load_next_returns_an_error_when_polled_after_completion() {
        let stream = futures_util::stream::iter([Ok(42)]);
        let mut future = pin!(LoadNext::new(stream));
        let mut cx = Context::from_waker(Waker::noop());

        assert!(matches!(future.as_mut().poll(&mut cx), Poll::Ready(Ok(42))));
        assert!(matches!(
            future.as_mut().poll(&mut cx),
            Poll::Ready(Err(diesel::result::Error::NotFound))
        ));
    }
}
