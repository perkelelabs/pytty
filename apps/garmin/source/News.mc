import Toybox.Application;
import Toybox.Background;
import Toybox.Lang;
import Toybox.Notifications;
import Toybox.System;

//! Looks every five minutes, the shortest time that the watch allows, whether an agent needs the
//! user. The answers of a question are buttons of its notification.
(:background)
class NewsService extends System.ServiceDelegate {
    function initialize() {
        ServiceDelegate.initialize();
    }

    function onTemporalEvent() as Void {
        if (Net.server().length() == 0) {
            Background.exit(null);
            return;
        }
        var after = Storage.getValue("after");
        Net.get("news", after == null ? {} : { "after" => after }, method(:onNews));
    }

    function onNews(code as Number, data as Dictionary or String or Null) as Void {
        if (code == 200 && data instanceof Dictionary) {
            Storage.setValue("after", data["after"] as Number);
            tell(data["news"] as Array);
        }
        Background.exit(null);
    }

    private function tell(news as Array) as Void {
        for (var i = 0; i < news.size(); i += 1) {
            show(news[i] as Dictionary);
        }
    }

    private function show(item as Dictionary) as Void {
        var state = item["state"] as String;
        var what = state.equals("blocked") ? Rez.Strings.Asks : state.equals("error") ? Rez.Strings.Error : Rez.Strings.Done;
        var place = [item["pane"], item["name"]];
        var actions = [] as Array;
        var choices = item["choices"];
        if (choices instanceof Array) {
            for (var i = 0; i < choices.size(); i += 1) {
                var choice = choices[i] as Array;
                actions.add({ :label => choice[1], :data => [item["pane"], item["name"], item["ask"], choice[0]] });
            }
        } else {
            actions.add({ :label => Application.loadResource(Rez.Strings.Reply), :data => place });
        }
        Notifications.showNotification(item["name"] as String, Application.loadResource(what) as String, {
            :body => item["text"] as String,
            :data => place as Notifications.NotificationDataType,
            :actions => actions as Array<Notifications.Action>,
            :dismissPrevious => false
        });
    }
}
