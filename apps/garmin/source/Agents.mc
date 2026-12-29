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
    //! The space whose agents show, `:terminals`, or null for the list of the spaces.
    private var _space as String or Symbol or Null = null;
    //! So many agents still show without their spaces.
    private const FEW = 5;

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

    //! The space of an agent: what its place has before the tab.
    private function space(item as Array) as String {
        var place = item[2] as String;
        var end = place.find(" · ");
        return end == null ? "" : place.substring(0, end) as String;
    }

    //! The name of a space, without its computer when all are on the same one.
    private function label(name as String) as String {
        var agents = (_data as Dictionary)["agents"] as Array;
        var end = name.find(": ");
        for (var i = 0; end != null && i < agents.size(); i += 1) {
            var place = (agents[i] as Array)[2] as String;
            if (place.find(name.substring(0, end + 2) as String) != 0) {
                end = null;
            }
        }
        if (end != null) {
            name = name.substring(end + 2, name.length()) as String;
        }
        return name.length() == 0 ? "PyTTY" : name;
    }

    private function spaces(agents as Array) as Array<String> {
        var names = [] as Array<String>;
        var last = Storage.getValue("space");
        for (var i = 0; i < agents.size(); i += 1) {
            var name = space(agents[i] as Array);
            if (names.indexOf(name) < 0) {
                names.add(name);
            }
        }
        // The one that was opened last is the first.
        if (last instanceof String && names.indexOf(last) > 0) {
            names.remove(last);
            names = ([last] as Array<String>).addAll(names) as Array<String>;
        }
        return names;
    }

    //! A row for a space: how many of its agents wait, work and are ready.
    private function spaceRow(name as String, agents as Array) as Row {
        var states = ["blocked", "done", "working"];
        var words = [Rez.Strings.Waiting, Rez.Strings.Ready, Rez.Strings.Working];
        var counts = [0, 0, 0];
        var all = 0;
        for (var i = 0; i < agents.size(); i += 1) {
            var item = agents[i] as Array;
            if (space(item).equals(name)) {
                all += 1;
                var state = states.indexOf(item[3]);
                if (state >= 0) {
                    counts[state] += 1;
                }
            }
        }
        var about = "";
        var color = Look.FAINT;
        for (var i = 0; i < 3; i += 1) {
            if (counts[i] > 0) {
                if (about.length() == 0) {
                    color = Look.color(states[i]);
                } else {
                    about += ", ";
                }
                about += counts[i] + " " + word(words[i]);
            }
        }
        return new Row(name, label(name), about.length() == 0 ? all.toString() : about, color);
    }

    private function add(rows as Array<Row>, item as Array, terminal as Boolean) as Void {
        var place = item[2] as String;
        if (_space != null && !terminal) {
            // The title has the space.
            var end = place.find(" · ");
            place = end == null ? place : place.substring(end + 3, place.length()) as String;
        }
        rows.add(new Row([item[0], item[1], terminal], item[1] as String, place, Look.color(item[3] as String?)));
    }

    private function build() as Void {
        var data = _data as Dictionary;
        var chosen = _at < _rows.size() ? _rows[_at].id : null;
        var rows = [] as Array<Row>;
        var agents = data["agents"] as Array;
        var terminals = data["terminals"] as Array;
        var names = spaces(agents);
        // A few agents need no spaces.
        var grouped = agents.size() > FEW && names.size() > 1;
        if (_space != null && (!grouped || (_space != :terminals && names.indexOf(_space as String) < 0))) {
            _space = null;
        }
        if (_space == null && grouped) {
            for (var i = 0; i < names.size(); i += 1) {
                rows.add(spaceRow(names[i], agents));
            }
        } else if (_space != :terminals) {
            for (var i = 0; i < agents.size(); i += 1) {
                var item = agents[i] as Array;
                if (_space == null || space(item).equals(_space)) {
                    add(rows, item, false);
                }
            }
        }
        if (rows.size() == 0 && _space == null) {
            rows.add(new Row(:none, word(Rez.Strings.NoAgents), "", Look.FAINT));
        }
        if (data["new_agent"] == true && _space != :terminals) {
            rows.add(new Row(:new, word(Rez.Strings.NewAgent), "", Look.WORKS));
        }
        if (_space == null && grouped && terminals.size() > 0) {
            rows.add(new Row(:terminals, word(Rez.Strings.Terminals), terminals.size().toString(), Look.FAINT));
        } else if (_space == null || _space == :terminals) {
            for (var i = 0; i < terminals.size(); i += 1) {
                add(rows, terminals[i] as Array, true);
            }
        }
        var quiet = Storage.getValue("quiet") == true;
        if (_space == null) {
            rows.add(new Row(:notify, word(Rez.Strings.Notify), word(quiet ? Rez.Strings.Off : Rez.Strings.On), Look.FAINT));
        }
        _title = _space == null ? "PyTTY" : _space == :terminals ? word(Rez.Strings.Terminals) : label(_space as String);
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

    //! Shows the agents of a space, or with null the spaces.
    private function enter(to as String or Symbol or Null) as Void {
        var from = _space;
        _space = to;
        _wanted = null;
        _at = 0;
        build();
        for (var i = 0; from != null && i < _rows.size(); i += 1) {
            if (same(_rows[i].id, from)) {
                _at = i;
            }
        }
        jump();
    }

    function back() as Boolean {
        if (_space == null) {
            return false;
        }
        enter(null);
        return true;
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
        } else if (id instanceof String) {
            Storage.setValue("space", id);
            enter(id);
        } else if (id == :terminals) {
            enter(:terminals);
        } else if (id == :new) {
            // Next to the first agent of the space.
            var near = _space != null ? _rows[0].id : null;
            var message = { "do" => "new" };
            if (near instanceof Array) {
                message["pane"] = near[0];
            }
            Net.act(message, method(:onDone));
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
