use thelemail_core::mailbox::body::Step;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Opening,
    Waiting,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Letter {
    Loading(Step),
    Drawing,
    Shown,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conversation {
    Single,
    Pending,
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sender {
    Silent,
    Checking(Option<Step>),
    Unchecked,
    Known,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Pending,
    Known,
    Absent,
    Failed,
}

pub fn settled(letter: Letter, conversation: Conversation) -> bool {
    match conversation {
        Conversation::Pending => false,
        Conversation::Ready => true,
        Conversation::Single => matches!(letter, Letter::Shown | Letter::Failed),
    }
}

pub fn phase(letter: Letter, conversation: Conversation, slow: bool) -> Phase {
    if settled(letter, conversation) {
        return if conversation == Conversation::Single && letter == Letter::Failed {
            Phase::Failed
        } else {
            Phase::Ready
        };
    }
    if slow { Phase::Waiting } else { Phase::Opening }
}

pub fn sender(received: bool, letter: Letter, check: Check) -> Sender {
    if !received {
        return Sender::Silent;
    }
    match (check, letter) {
        (Check::Known, _) => Sender::Known,
        (Check::Absent, _) | (Check::Pending | Check::Failed, Letter::Failed) => Sender::Silent,
        (Check::Failed, _) => Sender::Unchecked,
        (Check::Pending, Letter::Loading(step)) => Sender::Checking(Some(step)),
        (Check::Pending, _) => Sender::Checking(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOADING: Letter = Letter::Loading(Step::Fetching);

    #[test]
    fn a_fast_letter_never_waits_in_view() {
        assert_eq!(phase(LOADING, Conversation::Single, false), Phase::Opening);
        assert_eq!(
            phase(Letter::Shown, Conversation::Single, false),
            Phase::Ready
        );
    }

    #[test]
    fn a_slow_letter_waits_until_it_is_on_screen() {
        assert_eq!(phase(LOADING, Conversation::Single, true), Phase::Waiting);
        assert_eq!(
            phase(Letter::Drawing, Conversation::Single, true),
            Phase::Waiting
        );
        assert_eq!(
            phase(Letter::Shown, Conversation::Single, true),
            Phase::Ready
        );
    }

    #[test]
    fn a_failed_letter_fails_only_on_its_own() {
        assert_eq!(
            phase(Letter::Failed, Conversation::Single, true),
            Phase::Failed
        );
        assert_eq!(
            phase(Letter::Failed, Conversation::Ready, true),
            Phase::Ready
        );
    }

    #[test]
    fn a_known_conversation_holds_the_letter_back() {
        assert_eq!(
            phase(Letter::Shown, Conversation::Pending, false),
            Phase::Opening
        );
    }

    #[test]
    fn the_sender_check_names_the_step_that_runs() {
        assert_eq!(
            sender(true, LOADING, Check::Pending),
            Sender::Checking(Some(Step::Fetching))
        );
        assert_eq!(
            sender(true, Letter::Shown, Check::Pending),
            Sender::Checking(None)
        );
        assert_eq!(sender(true, LOADING, Check::Known), Sender::Known);
    }

    #[test]
    fn a_failed_check_says_so_and_sent_mail_stays_silent() {
        assert_eq!(
            sender(true, Letter::Shown, Check::Failed),
            Sender::Unchecked
        );
        assert_eq!(sender(true, Letter::Failed, Check::Pending), Sender::Silent);
        assert_eq!(sender(false, LOADING, Check::Pending), Sender::Silent);
    }
}
