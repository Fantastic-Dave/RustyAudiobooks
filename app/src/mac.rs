//! What a Mac does in its own way: links arrive as messages to the running app, and Quit ends the program at once.
use objc2::{AnyThread, MainThreadMarker, define_class, msg_send, rc::Retained, runtime::{AnyObject, NSObject}, sel};
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSNotification, NSNotificationCenter, NSString, ns_string};

const fn code(c: &[u8; 4]) -> u32 { u32::from_be_bytes(*c) }
define_class!(
    // SAFETY: NSObject has no rules for subclasses, and this one keeps nothing that would need cleaning up.
    #[unsafe(super(NSObject))]
    #[name = "RustyAudiobooksEvents"]
    struct Events;
    impl Events {
        /// The browser coming back from single sign-on.
        #[unsafe(method(openLink:reply:))]
        fn open_link(&self, event: &AnyObject, _reply: &AnyObject) {
            // SAFETY: AppKit calls this with an NSAppleEventDescriptor, whose direct object is the address.
            let link: Option<Retained<NSString>> = unsafe { let d: Option<Retained<AnyObject>> = msg_send![event, paramDescriptorForKeyword: code(b"----")]; d.and_then(|d| msg_send![&*d, stringValue]) };
            if let Some(l) = link { crate::desktop::asked(l.to_string()) }
        }
        #[unsafe(method(quitting:))]
        fn quitting(&self, _: &NSNotification) { crate::desktop::finish() }
    }
);
/// Starts listening. Called once, on the main thread, before the first window appears.
pub fn listen() {
    // SAFETY: both methods exist on Events with these arguments, and Events is kept for as long as the app runs.
    unsafe {
        let e: Retained<Events> = msg_send![Events::alloc(), init]; let e: &'static Events = Box::leak(Box::new(e));
        let m: Option<Retained<AnyObject>> = msg_send![objc2::class!(NSAppleEventManager), sharedAppleEventManager];
        if let Some(m) = m { let _: () = msg_send![&*m, setEventHandler: e, andSelector: sel!(openLink:reply:), forEventClass: code(b"GURL"), andEventID: code(b"GURL")]; }
        NSNotificationCenter::defaultCenter().addObserver_selector_name_object(e, sel!(quitting:), Some(ns_string!("NSApplicationWillTerminateNotification")), None);
    }
}
/// The same as choosing Quit from the menu, once whatever is happening now is over.
pub fn quit() {
    // SAFETY: a plain message to the running application, on the main thread.
    if let Some(m) = MainThreadMarker::new() { unsafe { let _: () = msg_send![&*NSApplication::sharedApplication(m), performSelector: sel!(terminate:), withObject: None::<&AnyObject>, afterDelay: 0f64]; } }
}
