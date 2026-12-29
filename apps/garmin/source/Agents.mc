import Toybox.Application;
import Toybox.Attention;
import Toybox.Background;
import Toybox.Lang;
import Toybox.Time;
import Toybox.WatchUi;

//! The first view: the agents, the most urgent first, and the other terminals.
class AgentsView extends RowsView {
    private var _poll as Poll;
    private var _data as Dictionary? = null;
    //! The state of each agent, to feel when one starts to wait.
    private var _states as Dictionary = {};
    //! The list is from pytty and not from the last visit.
    private var _fresh as Boolean = false;
    //! What the user chose in the old list. After a new start of pytty its number can be that of
    //! another agent, so it opens only when the new list has it with the same name.
    private var _wanted as Array? = null;

    function initialize() {
        RowsView.initialize("PyTTY", [] as Array<Row>);
        _poll = new Poll("agents", {}, method(:onNews));
        say(Net.server().length() == 0 ? word(Rez.Strings.NoServer) : word(Rez.Strings.Loading),
            Net.server().length() == 0 ? word(Rez.Strings.NoServerAbout) : "");
        // The way through the phone takes a second or more. The last list shows until then.
        var last = Storage.getValue("list");
        if (last instanceof Dictionary && Net.server().length() > 0) {
            _data = last;
            build();
            _title = word(Rez.Strings.Loading);
        }
    }

    //! One row that says what is wrong.
    private function say(name as String, about as String) as Void {
        _rows = [new Row(:server, name, about, Look.FAINT)] as Array<Row>;
        _at = 0;
        WatchUi.requestUpdate();
    }

    function onShow() as Void {
        if (Net.server().length() > 0) {
            _poll.start();
        }
    }

    function onHide() as Void {
        RowsView.onHide();
        _fresh = false;
        _poll.stop();
    }

    function onNews(code as Number, data as Dictionary or String or Null) as Void {
        if (code == 200) {
            _data = data as Dictionary;
            Storage.setValue("speech", _data["speech"] == true);
            Storage.setValue("after", _data["after"] as Number);
            feel(_data["agents"] as Array);
            build();
            _fresh = true;
            open();
            Storage.setValue("list", _data as Dictionary<Application.PropertyKeyType, Application.PropertyValueType>);
        } else if (_data == null) {
            say(word(Net.problem(code)), code.toString());
        } else {
            // The old list is better than none.
            _title = word(Net.problem(code));
        }
        WatchUi.requestUpdate();
    }

    private function open() as Void {
        var wanted = _wanted;
        _wanted = null;
        for (var i = 0; wanted != null && i < _rows.size(); i += 1) {
            var id = _rows[i].id;
            if (id instanceof Array && (id[0] as Object).equals(wanted[0]) && (id[1] as Object).equals(wanted[1])) {
                onRow(_rows[i]);
                return;
            }
        }
    }

    private function feel(agents as Array) as Void {
        var states = {};
        var felt = false;
        for (var i = 0; i < agents.size(); i += 1) {
            var agent = agents[i] as Array;
            var pane = agent[0] as Object;
            var state = agent[3] as Object;
            var before = _states[pane];
            states[pane] = state;
            if (before != null && !before.equals(state) && (state.equals("blocked") || state.equals("done"))) {
                felt = true;
            }
        }
        _states = states;
        if (felt) {
            buzz(true);
        }
    }

    private function build() as Void {
        var data = _data as Dictionary;
        var chosen = _at < _rows.size() ? _rows[_at].id : null;
        var rows = [] as Array<Row>;
        var lists = [data["agents"], data["terminals"]] as Array<Array>;
        for (var list = 0; list < 2; list += 1) {
            for (var i = 0; i < lists[list].size(); i += 1) {
                var item = lists[list][i] as Array;
                var state = item[3] as String?;
                rows.add(new Row([item[0], item[1], list == 1], item[1] as String, item[2] as String, Look.color(state)));
            }
            if (list == 0) {
                if (rows.size() == 0) {
                    rows.add(new Row(:none, word(Rez.Strings.NoAgents), "", Look.FAINT));
                }
                if (data["new_agent"] == true) {
                    rows.add(new Row(:new, word(Rez.Strings.NewAgent), "", Look.WORKS));
                }
            }
        }
        var quiet = Storage.getValue("quiet") == true;
        rows.add(new Row(:notify, word(Rez.Strings.Notify), word(quiet ? Rez.Strings.Off : Rez.Strings.On), Look.FAINT));
        _title = "PyTTY";
        // The same agent stays chosen when the order changes, but the first place stays first.
        var at = _at < rows.size() ? _at : rows.size() - 1;
        for (var i = 0; _at > 0 && i < rows.size(); i += 1) {
            if (same(rows[i].id, chosen)) {
                at = i;
            }
        }
        _rows = rows;
        if (at != _at) {
            _at = at;
            move(0);
        }
    }

    private function same(a as Object, b as Object?) as Boolean {
        if (a instanceof Array && b instanceof Array) {
            return (a[0] as Object).equals(b[0]);
        }
        return b != null && a.equals(b);
    }

    function onRow(row as Row) as Void {
        var id = row.id;
        if (id instanceof Array && !_fresh) {
            _wanted = id;
        } else if (id instanceof Array) {
            var view = new TalkView(id[0] as Number, id[1] as String, id[2] as Boolean);
            WatchUi.pushView(view, new TalkDelegate(view), WatchUi.SLIDE_LEFT);
        } else if (id == :new) {
            Net.act({ "do" => "new" }, method(:onDone));
        } else if (id == :notify) {
            var quiet = Storage.getValue("quiet") != true;
            Storage.setValue("quiet", quiet);
            if (quiet) {
                Background.deleteTemporalEvent();
            } else {
                Background.registerForTemporalEvent(new Time.Duration(5 * 60));
            }
            build();
            WatchUi.requestUpdate();
        } else if (id == :server) {
            var server = Net.server();
            WatchUi.pushView(new WatchUi.TextPicker(server.length() == 0 ? "https://" : server),
                new WriteDelegate(method(:onServer)), WatchUi.SLIDE_LEFT);
        }
    }

    function onServer(text as String) as Void {
        Properties.setValue("server", text);
        say(word(Rez.Strings.Loading), "");
    }

    function onDone(code as Number, data as Dictionary or String or Null) as Void {
        told(code, data);
    }
}

//! Says how something went: a short word, or what pytty says of the problem.
function told(code as Number, data as Dictionary or String or Null) as Void {
    var text = word(Rez.Strings.Sent);
    if (code != 200) {
        text = word(code == 409 ? Rez.Strings.Changed : code == 404 ? Rez.Strings.Gone : code > 0 && code != 403 ? Rez.Strings.Failed : Net.problem(code));
    }
    buzz(code != 200);
    WatchUi.showToast(text, null);
}

function buzz(long as Boolean) as Void {
    if (Attention has :vibrate) {
        var profile = long ? [new Attention.VibeProfile(75, 200), new Attention.VibeProfile(0, 100), new Attention.VibeProfile(75, 200)]
            : [new Attention.VibeProfile(50, 60)];
        Attention.vibrate(profile as Array<Attention.VibeProfile>);
    }
}

//! The keyboard of the watch.
class WriteDelegate extends WatchUi.TextPickerDelegate {
    private var _done as Method;

    function initialize(done as Method) {
        TextPickerDelegate.initialize();
        _done = done;
    }

    function onTextEntered(text as String, changed as Boolean) as Boolean {
        if (text.length() > 0) {
            _done.invoke(text);
        }
        return true;
    }
}
