//! The sidebar's places: Everything, then each of the lists, as Corkboard has its places. A place is only a filter, the
//! text the filter bar reads, so choosing one fills the bar and a filter typed there lights the place it matches. The
//! Saved Searches under them are Typecase's, kept in the settings.

use gpui_kit::assets::IconName;
use redpen_core::{Lists, SavedSearch};
use typecase::Filters;

/// A place in the sidebar, which shows one of the lists or all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    All,
    Review,
    Team,
    Mine,
    Following,
    Picked,
}

impl Place {
    pub const ALL: [Place; 6] = [
        Place::All,
        Place::Review,
        Place::Team,
        Place::Mine,
        Place::Following,
        Place::Picked,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Place::All => "Everything",
            Place::Review => "Review Queue",
            Place::Team => "Team Requests",
            Place::Mine => "Your Pulls",
            Place::Following => "Following",
            Place::Picked => "Picked",
        }
    }

    /// The filter it is, as the filter bar writes it. The Review Queue's main part is Direct Requests and Returns;
    /// Team Requests have a place of their own, as they have a section.
    pub fn query(self) -> &'static str {
        match self {
            Place::All => "",
            Place::Review => "is:direct is:return",
            Place::Team => "is:team",
            Place::Mine => "is:mine",
            Place::Following => "is:following",
            Place::Picked => "is:picked",
        }
    }

    /// The Command that goes to it, from the View menu.
    pub fn command(self) -> &'static str {
        match self {
            Place::All => "place.all",
            Place::Review => "place.review",
            Place::Team => "place.team",
            Place::Mine => "place.mine",
            Place::Following => "place.following",
            Place::Picked => "place.picked",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Place::All => IconName::Inbox,
            Place::Review => IconName::Eye,
            Place::Team => IconName::Users,
            Place::Mine => IconName::GitPullRequest,
            Place::Following => IconName::Star,
            Place::Picked => IconName::Bookmark,
        }
    }

    /// How many pull requests it holds, of `lists` before any filter.
    pub fn count(self, lists: &Lists) -> usize {
        match self {
            Place::All => {
                lists.picked.len()
                    + lists.review.len()
                    + lists.team.len()
                    + lists.your_move.len()
                    + lists.waiting.len()
                    + lists.drafts.len()
                    + lists.following.len()
            }
            Place::Review => lists.review.len(),
            Place::Team => lists.team.len(),
            Place::Mine => lists.your_move.len() + lists.waiting.len() + lists.drafts.len(),
            Place::Following => lists.following.len(),
            Place::Picked => lists.picked.len(),
        }
    }

    /// Whether it's listed: the Review Queue and Your Pulls always, the rest only with something in them, so a place
    /// that would always be empty for you isn't in the way.
    pub fn listed(self, lists: &Lists) -> bool {
        matches!(self, Place::All | Place::Review | Place::Mine) || self.count(lists) > 0
    }

    pub fn filters(self) -> Filters {
        Filters::from_query(self.query(), &redpen_core::filter_kinds())
    }

    /// The place `filters` are, if they're exactly one.
    pub fn of(filters: &Filters) -> Option<Place> {
        Place::ALL
            .into_iter()
            .find(|place| same(&place.filters(), filters))
    }
}

/// Whether two filters find the same things: the same pills in any order, and the same words, as Typecase's Saved
/// Searches compare them.
pub fn same(a: &Filters, b: &Filters) -> bool {
    a.text.trim() == b.text.trim()
        && a.pills.len() == b.pills.len()
        && a.pills.iter().all(|pill| b.pills.contains(pill))
}

/// The settings' Saved Searches as the sidebar's list has them.
pub fn to_typecase(searches: &[SavedSearch]) -> Vec<typecase::SavedSearch> {
    searches
        .iter()
        .map(|search| typecase::SavedSearch::new(search.name.clone(), search.query.clone()))
        .collect()
}

/// The sidebar's list of Saved Searches as the settings keep them.
pub fn from_typecase(searches: &[typecase::SavedSearch]) -> Vec<SavedSearch> {
    searches
        .iter()
        .map(|search| SavedSearch {
            name: search.name.clone(),
            query: search.query.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Place, same};
    use redpen_core::{Lists, filter_kinds};
    use typecase::Filters;

    fn read(text: &str) -> Filters {
        Filters::from_query(text, &filter_kinds())
    }

    #[test]
    fn an_empty_filter_is_everything() {
        assert_eq!(Place::of(&read("")), Some(Place::All));
    }

    #[test]
    fn a_filter_typed_in_another_order_still_lights_its_place() {
        assert_eq!(Place::of(&read("is:return is:direct")), Some(Place::Review));
    }

    #[test]
    fn a_filter_with_more_in_it_is_no_place() {
        assert_eq!(Place::of(&read("is:mine is:failing")), None);
        assert_eq!(Place::of(&read("is:mine flaky")), None);
    }

    #[test]
    fn filters_differing_only_in_spaces_are_the_same() {
        assert!(same(&read("is:team  "), &read("is:team")));
    }

    #[test]
    fn every_place_is_gone_to_by_a_command() {
        for place in Place::ALL {
            assert!(
                crate::commands::COMMANDS.contains(&place.command()),
                "{place:?}"
            );
        }
    }

    #[test]
    fn empty_lists_still_list_the_review_queue_and_your_pulls() {
        let lists = Lists::default();
        let listed: Vec<Place> = Place::ALL
            .into_iter()
            .filter(|place| place.listed(&lists))
            .collect();
        assert_eq!(listed, [Place::All, Place::Review, Place::Mine]);
    }
}
