//! The reads of one fan-out that a Context Source can't tell apart.

use crate::{
    FederationService,
    read_fan_out::{ForwardedGetConditions, ForwardedRead},
    request_identity::RequestIdentity,
    shared_answers::AnswerReader,
};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use std::{
    collections::{HashMap, hash_map::Entry},
    time::Duration,
};
use url::Url;

/// One registration's read, and its hold on the answer it shares.
pub(crate) struct AskedRead {
    /// The registration whose source is asked.
    pub(crate) registration: ContextSourceRegistration,
    /// The read its source is sent.
    pub(crate) read: ForwardedRead,
    /// The answers it reads together with the other registrations whose request
    /// doesn't differ; `None` where every other request does.
    pub(crate) answers: Option<AnswerReader>,
}

impl FederationService {
    /// `targets` in groups, each of the registrations whose requests don't
    /// differ. A group asks its source as one registration would.
    ///
    /// The requests are compared as they are built to be sent. Only reads of one
    /// URL can be alike, so no other is built for it.
    pub(crate) async fn alike_reads(
        &self,
        targets: Vec<(ContextSourceRegistration, ForwardedRead)>,
        conditions: ForwardedGetConditions<'_>,
    ) -> Vec<Vec<AskedRead>> {
        let mut reads_of: HashMap<&Url, usize> = HashMap::new();
        for url in targets.iter().filter_map(|(_, read)| read.url()) {
            *reads_of.entry(url).or_default() += 1;
        }
        let comparable: Vec<bool> = targets
            .iter()
            .map(|(_, read)| read.url().and_then(|url| reads_of.get(url)).is_some_and(|reads| *reads > 1))
            .collect();
        let mut groups: Vec<Vec<(ContextSourceRegistration, ForwardedRead)>> = Vec::with_capacity(targets.len());
        let mut group_of: HashMap<RequestIdentity, usize> = HashMap::new();
        for (target, comparable) in targets.into_iter().zip(comparable) {
            let identity = if comparable {
                // Boxed: most fan-outs compare nothing, and would carry the request built for it inline.
                Box::pin(self.request_identity(conditions.read_of(&target.0), &target.1)).await
            } else {
                None
            };
            let alike = identity.and_then(|identity| match group_of.entry(identity) {
                Entry::Occupied(group) => Some(*group.get()),
                Entry::Vacant(free) => {
                    free.insert(groups.len());
                    None
                }
            });
            match alike.and_then(|group| groups.get_mut(group)) {
                Some(group) => group.push(target),
                None => groups.push(vec![target]),
            }
        }
        groups.into_iter().map(|group| self.sharing(group)).collect()
    }

    /// The reads of one group, reading their answers together when there are
    /// several.
    fn sharing(&self, group: Vec<(ContextSourceRegistration, ForwardedRead)>) -> Vec<AskedRead> {
        let mut readers = if group.len() > 1 {
            let longest = group
                .iter()
                .map(|(registration, _)| self.timeout_for(registration))
                .max()
                .unwrap_or(Duration::ZERO);
            AnswerReader::group(group.len(), longest)
        } else {
            Vec::new()
        }
        .into_iter();
        group
            .into_iter()
            .map(|(registration, read)| AskedRead {
                registration,
                read,
                answers: readers.next(),
            })
            .collect()
    }
}
