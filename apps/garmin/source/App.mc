import Toybox.Application;
import Toybox.Background;
import Toybox.Lang;
import Toybox.Notifications;
import Toybox.System;
import Toybox.Time;
import Toybox.Timer;
import Toybox.WatchUi;

//! The agents of a pytty on the wrist (docs/garmin.md).
(:background, :glance)
class PyttyApp extends Application.AppBase {
    //! What the user chose in a notification, until the first view is there.
    private var _chosen as Array? = null;
    private var _timer as Timer.Timer? = null;

    function initialize() {
        AppBase.initialize();
    }

    (:typecheck([disableBackgroundCheck, disableGlanceCheck]))
    function getInitialView() as [Views] or [Views, InputDelegates] {
        if (Storage.getValue("quiet") != true) {
            Background.registerForTemporalEvent(new Time.Duration(5 * 60));
        }
        Notifications.registerForNotificationMessages(method(:onNotification));
        var view = new AgentsView();
        return [view, new RowsDelegate(view)];
    }

    (:typecheck(disableBackgroundCheck))
    function getGlanceView() as [GlanceView] or [GlanceView, GlanceViewDelegate] or Null {
        return [new PyttyGlance()];
    }

    (:typecheck(disableGlanceCheck))
    function getServiceDelegate() as [System.ServiceDelegate] {
        return [new NewsService()];
    }

    (:typecheck([disableBackgroundCheck, disableGlanceCheck]))
    function onNotification(message as Notifications.NotificationMessage) as Void {
        if (message.type != Notifications.NOTIFICATION_MESSAGE_TYPE_SELECTED) {
            return;
        }
        var action = message.action;
        var data = message.data;
        _chosen = (action instanceof Array ? action : data) as Array?;
        _timer = new Timer.Timer();
        _timer.start(method(:onChosen), 300, false);
    }

    //! `[pane, name]` opens the agent, `[pane, name, question, answer]` answers it at once.
    (:typecheck([disableBackgroundCheck, disableGlanceCheck]))
    function onChosen() as Void {
        var chosen = _chosen;
        _chosen = null;
        if (chosen == null || chosen.size() < 2) {
            return;
        }
        var view = new TalkView(chosen[0] as Number, chosen[1] as String, false);
        WatchUi.pushView(view, new TalkDelegate(view), WatchUi.SLIDE_LEFT);
        if (chosen.size() >= 4) {
            view.answer(chosen[2] as String, chosen[3] as Number);
        }
    }
}
