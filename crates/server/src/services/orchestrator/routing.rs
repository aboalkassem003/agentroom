//! Pure routing rules: who replies to a new message, and in what order.
//!
//! - An agent never replies to its own message.
//! - `mention_only`: only mentioned members reply.
//! - `lead_review`: a user message goes to the lead (then to anyone else mentioned);
//!   the lead's own messages go to the members it mentions; any other member's reply
//!   goes back to the lead.

use agentroom_shared::{AuthorKind, GroupMode};
use mongodb::bson::oid::ObjectId;

#[derive(Debug, Clone)]
pub struct RoutingInput<'a> {
    pub mode: GroupMode,
    pub members: &'a [ObjectId],
    pub lead_agent_id: Option<ObjectId>,
    pub author_kind: AuthorKind,
    pub author_id: ObjectId,
    /// Group members @mentioned by the message, in the order the client stored them.
    pub mentioned: &'a [ObjectId],
}

/// Agent ids that should reply, in the order they should run.
pub fn recipients(input: &RoutingInput<'_>) -> Vec<ObjectId> {
    let lead = input.lead_agent_id.filter(|id| input.members.contains(id));
    let mut out: Vec<ObjectId> = Vec::new();
    let push = |out: &mut Vec<ObjectId>, id: ObjectId| {
        if id != input.author_id && input.members.contains(&id) && !out.contains(&id) {
            out.push(id);
        }
    };
    let mentioned = || {
        input
            .mentioned
            .iter()
            .copied()
            .filter(|id| *id != input.author_id && input.members.contains(id))
    };

    match input.mode {
        GroupMode::MentionOnly => {
            for id in mentioned() {
                push(&mut out, id);
            }
        }
        GroupMode::LeadReview => match input.author_kind {
            AuthorKind::User => {
                if let Some(lead) = lead {
                    push(&mut out, lead);
                }
                for id in mentioned() {
                    push(&mut out, id);
                }
            }
            // The lead delegates by mentioning; it is not woken by its own message.
            AuthorKind::Agent if lead == Some(input.author_id) => {
                for id in mentioned() {
                    push(&mut out, id);
                }
            }
            // Everyone else reports back to the lead.
            AuthorKind::Agent => {
                if let Some(lead) = lead {
                    push(&mut out, lead);
                }
            }
        },
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids() -> (ObjectId, ObjectId, ObjectId) {
        (ObjectId::new(), ObjectId::new(), ObjectId::new())
    }

    #[test]
    fn mention_only_answers_only_mentions_in_order_and_never_the_author() {
        let (a, b, c) = ids();
        let members = vec![a, b, c];
        let input = RoutingInput {
            mode: GroupMode::MentionOnly,
            members: &members,
            lead_agent_id: None,
            author_kind: AuthorKind::User,
            author_id: ObjectId::new(),
            mentioned: &[b, a, b],
        };
        assert_eq!(recipients(&input), vec![b, a]);

        // An agent mentioning itself gets nothing; mentioning a peer triggers the peer.
        let self_talk = RoutingInput {
            author_kind: AuthorKind::Agent,
            author_id: a,
            mentioned: &[a],
            ..input.clone()
        };
        assert!(recipients(&self_talk).is_empty());
        let to_peer = RoutingInput {
            author_kind: AuthorKind::Agent,
            author_id: a,
            mentioned: &[c],
            ..input.clone()
        };
        assert_eq!(recipients(&to_peer), vec![c]);
    }

    #[test]
    fn mentions_outside_the_member_list_are_ignored() {
        let (a, b, _) = ids();
        let outsider = ObjectId::new();
        let members = vec![a];
        let input = RoutingInput {
            mode: GroupMode::MentionOnly,
            members: &members,
            lead_agent_id: Some(b), // a lead who is not a member is ignored too
            author_kind: AuthorKind::User,
            author_id: ObjectId::new(),
            mentioned: &[b, outsider, a],
        };
        assert_eq!(recipients(&input), vec![a]);
    }

    #[test]
    fn lead_review_user_message_runs_lead_first_then_other_mentions() {
        let (lead, coder, reviewer) = ids();
        let members = vec![lead, coder, reviewer];
        let input = RoutingInput {
            mode: GroupMode::LeadReview,
            members: &members,
            lead_agent_id: Some(lead),
            author_kind: AuthorKind::User,
            author_id: ObjectId::new(),
            mentioned: &[reviewer],
        };
        assert_eq!(recipients(&input), vec![lead, reviewer]);
    }

    #[test]
    fn lead_review_lead_delegates_by_mention_and_is_not_woken_by_itself() {
        let (lead, coder, reviewer) = ids();
        let members = vec![lead, coder, reviewer];
        let input = RoutingInput {
            mode: GroupMode::LeadReview,
            members: &members,
            lead_agent_id: Some(lead),
            author_kind: AuthorKind::Agent,
            author_id: lead,
            mentioned: &[lead, coder],
        };
        assert_eq!(recipients(&input), vec![coder]);
    }

    #[test]
    fn lead_review_member_replies_go_back_to_the_lead_only() {
        let (lead, coder, reviewer) = ids();
        let members = vec![lead, coder, reviewer];
        let input = RoutingInput {
            mode: GroupMode::LeadReview,
            members: &members,
            lead_agent_id: Some(lead),
            author_kind: AuthorKind::Agent,
            author_id: coder,
            mentioned: &[reviewer],
        };
        assert_eq!(recipients(&input), vec![lead]);
    }

    #[test]
    fn lead_review_without_a_lead_falls_back_to_mentions_only() {
        let (a, b, _) = ids();
        let members = vec![a, b];
        let from_user = RoutingInput {
            mode: GroupMode::LeadReview,
            members: &members,
            lead_agent_id: None,
            author_kind: AuthorKind::User,
            author_id: ObjectId::new(),
            mentioned: &[b, a],
        };
        assert_eq!(recipients(&from_user), vec![b, a]);

        let from_agent = RoutingInput {
            author_kind: AuthorKind::Agent,
            author_id: a,
            ..from_user
        };
        assert!(recipients(&from_agent).is_empty());
    }
}
