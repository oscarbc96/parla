/// What a provider supports; the UI shows a feature only when present.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub threads: bool,
    pub edit: bool,
    pub delete: bool,
    pub typing: bool,
    pub presence: bool,
    /// Other people's presence can be watched (`ChatProvider::watch_presence`).
    pub presence_watch: bool,
    /// A direct message can be opened with anyone (`ChatProvider::open_direct`).
    pub open_direct: bool,
    /// A group conversation can be opened with several people
    /// (`ChatProvider::open_group`).
    pub group_direct: bool,
    /// A direct or group conversation can be hidden
    /// (`ChatProvider::close_conversation`).
    pub close_direct: bool,
    pub scheduled_send: bool,
    pub live_calls: bool,
    /// People can be rung into a live call (`ChatProvider::invite_to_live_call`).
    pub live_call_invite: bool,
    /// A call window surface can be built (`ChatProvider::call_surface`).
    pub call_surface: bool,
    /// A native call join can be built (`ChatProvider::native_call_join`).
    pub native_calls: bool,
    /// A relay call join can be built (`ChatProvider::relay_call_join`): the
    /// call's media goes through a packet relay.
    pub relay_calls: bool,
    /// Relay calls are end-to-end encrypted (the join carries
    /// `RelayCallJoin::e2ee`). Without it the app refuses relay calls.
    pub call_e2ee: bool,
    /// Webinars can be started and run (`ChatProvider::start_webinar` and
    /// the role, attendee, hand and question methods after it).
    pub call_webinars: bool,
    /// Guest links can be made for a call (`ChatProvider::call_guest_link`).
    pub call_guests: bool,
    pub custom_emoji: bool,
    /// Canvas documents can be read (`ChatProvider::canvas` and
    /// `ChatProvider::conversation_canvas`).
    pub canvases: bool,
    /// Lists can be read (`ChatProvider::list`).
    pub lists: bool,
    pub workflows: bool,
    pub user_groups: bool,
    pub search: bool,
    pub reminders: bool,
    /// The provider moves one of its reminders to a later time
    /// (`ChatProvider::snooze_reminder`). Needs `reminders`.
    pub reminder_snooze: bool,
    /// The provider keeps reminders about a message
    /// (`ChatProvider::remind_message`). Needs `reminders`.
    pub message_reminders: bool,
    /// The provider keeps repeating reminders ("every monday"). Needs
    /// `reminders`; without it Parla refuses a repeating time.
    pub reminder_repeat: bool,
    /// The provider reminds other people or conversations (`/remind @ana ..`).
    /// Needs `reminders`; without it Parla refuses a target other than the user.
    pub reminder_for_others: bool,
    pub dnd: bool,
    pub status: bool,
    /// The own profile (names, title, pronouns, custom fields) can be edited
    /// (`ChatProvider::set_profile`, `profile_fields`).
    pub profile_edit: bool,
    /// The own photo can be set and removed (`ChatProvider::set_photo`,
    /// `remove_photo`).
    pub profile_photo: bool,
    pub pins: bool,
    pub bookmarks: bool,
    pub saved: bool,
    /// The provider has an activity feed (`ChatProvider::activity`,
    /// `mark_activity_read`).
    pub activity: bool,
    /// Saved items can be marked done, archived and given a due date
    /// (`ChatProvider::update_saved`).
    pub saved_manage: bool,
    /// Saved items can be archived and unarchived (`SavedChange::archived`).
    pub saved_archive: bool,
    pub thread_inbox: bool,
    /// Threads can be followed and unfollowed (`ChatProvider::set_thread_followed`).
    pub thread_follow: bool,
    pub notify_prefs: bool,
    /// Highlight keywords the provider keeps. Every successful `notify_prefs`
    /// read emits a `NotifyKeywordsChanged` snapshot, empty when there are none.
    /// Needs `notify_prefs`.
    pub notify_keywords: bool,
    /// Members can be looked up by id (`ChatProvider::members`).
    pub member_lookup: bool,
    /// The member directory may be incomplete (the provider pages it with a
    /// cap or streams it), so a full list of people can miss some.
    pub members_partial: bool,
    /// Channels can be created, browsed, joined, left, archived, renamed,
    /// given a topic and a description, and people invited to them
    /// (`ChatProvider::create_channel` and the methods after it).
    pub channel_admin: bool,
    /// A member can be removed from a channel (`ChatProvider::remove_member`).
    pub remove_member: bool,
    /// The workspace has app commands that can be listed and run
    /// (`ChatProvider::app_commands`, `ChatProvider::run_app_command`).
    pub app_commands: bool,
    /// A me-message ("/me waves", shown as an action line) can be sent
    /// (`ChatProvider::send_me`).
    pub me_messages: bool,
    /// Controls in app messages can be pressed (`ChatProvider::press_control`)
    /// and app forms submitted (`ChatProvider::submit_form`).
    pub interactive_controls: bool,
    /// Apps offer shortcuts (`ChatProvider::app_shortcuts`, `run_shortcut`).
    pub app_shortcuts: bool,
    /// A file the user uploaded can be deleted (`ChatProvider::delete_file`);
    /// the message actions offer "Delete file" on their own messages.
    pub delete_files: bool,
    /// Forwards a message, with an optional note, to another conversation
    /// (`ChatProvider::forward`).
    pub forward: bool,
    /// A conversation can be fetched by id (`ChatProvider::conversation`), for
    /// a live change to one the app does not hold yet.
    pub conversation_lookup: bool,
    /// Stars are kept by the provider too (`ChatProvider::set_conversation_starred`):
    /// Parla's own starred list is sent there as it changes, and the provider's
    /// set is read back (`ChatProvider::starred_conversations`, `StarredChanged`).
    pub conversation_stars: bool,
    /// The provider keeps the user's own sidebar sections
    /// (`ChatProvider::sidebar_sections` and the methods after it); Parla's
    /// custom sections sync with them both ways.
    pub sidebar_sections: bool,
    /// The provider keeps the user's drafts (`ChatProvider::drafts` and
    /// `put_draft`, `ProviderEvent::DraftChanged`): a draft follows the user
    /// to their other devices.
    pub drafts_sync: bool,
    /// Files can be uploaded and their metadata and bytes read
    /// (`ChatProvider::upload`, file downloads).
    pub files: bool,
    /// Conversations can be marked read (`ChatProvider::mark_read`).
    pub read_state: bool,
    /// Messages can be searched (`ChatProvider::search_messages`).
    pub search_messages: bool,
    /// Files can be searched (`ChatProvider::search_files`).
    pub search_files: bool,
    /// Every file in the workspace can be listed, newest first, by type and
    /// person (`ChatProvider::list_files`).
    pub list_files: bool,
    /// The orders of [`crate::SearchQuery::sort`] the provider's server
    /// applies to message search; any other is applied by the app to the
    /// hits it has loaded.
    pub search_sorts: &'static [crate::SearchSort],
}
