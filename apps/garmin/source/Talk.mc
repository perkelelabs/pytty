import Toybox.Application;
import Toybox.Graphics;
import Toybox.Lang;
import Toybox.System;
import Toybox.Timer;
import Toybox.WatchUi;

//! The conversation of an agent, or the text of a terminal.
class TalkView extends WatchUi.View {
    //! The last answers by number of the agent, which show until the new one is here.
    private static var _kept as Dictionary = {};
    private static var _order as Array = [];
    private var _pane as Number;
    private var _name as String;
    private var _terminal as Boolean;
    private var _poll as Poll;
    //! The texts, each with who says it, and what the agent does and asks now.
    private var _talk as Array = [];
    private var _data as Dictionary = {};
    private var _problem as String? = null;
    //! `[text, kind]` for each line of the screen, made in `onUpdate`.
    private var _lines as Array = [];
    private var _changed as Boolean = true;
    //! The line where the newest thing to read starts.
    private var _start as Number = 0;
    private var _top as Number = 0;
    //! The user did not scroll away from the newest text.
    private var _follows as Boolean = true;
    private var _line as Number = 30;
    private var _room as Number = 300;
    private var _drag as Number? = null;
    private var _size as Number = 0;
    //! Until this time of the timer the title says that the message is sent. A toast would take
    //! the next press of a button.
    private var _sent as Number = 0;
    //! What the user did is on its way.
    private var _sends as Boolean = false;
    //! The text is from the last visit.
    private var _old as Boolean = false;
    private var _timer as Timer.Timer = new Timer.Timer();

    function initialize(pane as Number, name as String, terminal as Boolean) {
        View.initialize();
        _pane = pane;
        _name = name;
        _terminal = terminal;
        _poll = new Poll(terminal ? "screen" : "read", { "pane" => pane }, method(:onNews));
        var kept = terminal ? null : _kept[pane];
        if (kept != null) {
            _talk = kept as Array;
            _old = true;
        }
    }

    function onShow() as Void {
        _poll.start();
    }

    function onHide() as Void {
        _poll.stop();
    }

    function onNews(code as Number, data as Dictionary or String or Null) as Void {
        if (code == 404) {
            // The agent ended, or pytty started again and gave it another number.
            WatchUi.popView(WatchUi.SLIDE_RIGHT);
            told(code, data);
            return;
        }
        if (code != 200) {
            _problem = word(code == 404 ? Rez.Strings.Gone : Net.problem(code));
            WatchUi.requestUpdate();
            return;
        }
        _problem = null;
        _old = false;
        var news = data as Dictionary;
        var asked = question() == null ? null : (question() as Dictionary)["id"];
        _data = news;
        if (_terminal) {
            _talk = [["screen", news["text"]]];
        } else {
            if (news["talk"] != null) {
                _talk = news["talk"] as Array;
                keep();
            }
            _poll.set("items", news["items"] as Object);
        }
        var asks = question();
        if (asks != null && !(asks["id"] as Object).equals(asked)) {
            buzz(true);
            _follows = true;
        }
        _changed = true;
        WatchUi.requestUpdate();
    }

    private function keep() as Void {
        if (_kept[_pane] == null) {
            _order.add(_pane);
            if (_order.size() > 8) {
                _kept.remove(_order[0]);
                _order = _order.slice(1, null);
            }
        }
        _kept[_pane] = _talk;
    }

    //! Shows at once that the press worked.
    private function send(message as Dictionary) as Void {
        _sends = true;
        WatchUi.requestUpdate();
        Net.act(message, method(:onDone));
    }

    private function question() as Dictionary? {
        return _data["ask"] as Dictionary?;
    }

    private function lay(dc as Dc) as Void {
        _changed = false;
        var width = (dc.getWidth() * 0.765).toNumber();
        var lines = [] as Array;
        _start = 0;
        for (var i = 0; i < _talk.size(); i += 1) {
            var item = _talk[i] as Array;
            var kind = item[0] as String;
            if (i > 0) {
                lines.add(["", "gap"]);
            }
            if (!kind.equals("tool")) {
                _start = lines.size();
            }
            Look.wrap(dc, item[1] as String, kind.equals("agent") || kind.equals("me") ? Look.text : Look.small, width, kind, lines);
        }
        var parts = [["now", "now"], ["screen", "screen"], ["work", "work"]];
        for (var i = 0; i < parts.size(); i += 1) {
            var text = _terminal ? null : _data[parts[i][0]];
            if (text instanceof String && text.length() > 0) {
                lines.add(["", "gap"]);
                if (i == 0) {
                    _start = lines.size();
                }
                Look.wrap(dc, text, i == 0 ? Look.text : Look.small, width, parts[i][1], lines);
            }
        }
        var asks = question();
        if (asks != null) {
            lines.add(["", "gap"]);
            _start = lines.size();
            Look.wrap(dc, asks["text"] as String, Look.text, width, "ask", lines);
            var choices = asks["choices"] as Array;
            for (var i = 0; i < choices.size(); i += 1) {
                Look.wrap(dc, (i + 1) + ". " + choices[i], Look.text, width, "choice", lines);
            }
        }
        _lines = lines;
        if (_follows) {
            // A long answer shows from its start, all else from its end.
            var end = last();
            _top = _start * _line;
            _top = _top > end || _terminal ? end : _top;
        }
        clamp();
    }

    private function last() as Number {
        var last = _lines.size() * _line + _line / 4 - _room;
        return last < 0 ? 0 : last;
    }

    private function clamp() as Void {
        var last = last();
        _top = _top < 0 ? 0 : _top > last ? last : _top;
    }

    function scroll(by as Number) as Void {
        _top += by * _line;
        clamp();
        _follows = _top >= last();
        WatchUi.requestUpdate();
    }

    function page(by as Number) as Void {
        scroll(by * (_room / _line - 1));
    }

    function drag(event as DragEvent) as Void {
        var y = event.getCoordinates()[1];
        if (event.getType() != WatchUi.DRAG_TYPE_START && _drag != null) {
            _top += (_drag as Number) - y;
            clamp();
            _follows = _top >= last();
            WatchUi.requestUpdate();
        }
        _drag = event.getType() == WatchUi.DRAG_TYPE_STOP ? null : y;
    }

    function onUpdate(dc as Dc) as Void {
        Look.fonts();
        var width = dc.getWidth();
        var height = dc.getHeight();
        dc.clearClip();
        dc.setColor(Look.WHITE, Graphics.COLOR_BLACK);
        dc.clear();
        if (dc has :setAntiAlias) {
            dc.setAntiAlias(true);
        }
        _line = dc.getFontHeight(Look.text) * 95 / 100;
        var from = (height * 0.165).toNumber();
        _room = (height * 0.675).toNumber();
        if (_changed) {
            lay(dc);
        }
        var left = (width * 0.115).toNumber();
        dc.setClip(0, from, width, _room);
        var first = _top / _line;
        for (var i = first; i < _lines.size(); i += 1) {
            var y = from + i * _line - _top;
            if (y > from + _room) {
                break;
            }
            var line = _lines[i] as Array;
            drawLine(dc, line[0] as String, line[1] as String, left, y);
        }
        dc.clearClip();
        var center = Graphics.TEXT_JUSTIFY_CENTER | Graphics.TEXT_JUSTIFY_VCENTER;
        var sent = _problem == null && _sent > System.getTimer();
        dc.setColor(sent ? Look.DONE : _problem == null ? Look.DIM : Look.ERROR, Graphics.COLOR_TRANSPARENT);
        var y = (height * 0.095).toNumber();
        var title = _sends ? word(Rez.Strings.Sending) : _old ? word(Rez.Strings.Loading) : sent ? word(Rez.Strings.Sent) : _problem == null ? _name : _problem as String;
        dc.drawText(width / 2, y, Look.small, Look.short(dc, title, Look.small, Look.chord(dc, y - height / 40) * 9 / 10), center);
        if (_lines.size() == 0 && _problem == null) {
            dc.drawText(width / 2, height / 2, Look.text, word(Rez.Strings.Loading), center);
        }
        var asks = question() != null;
        Look.button(dc, asks ? Look.ASKS : Look.WHITE);
        dc.setColor(asks ? Look.ASKS : Look.WHITE, Graphics.COLOR_TRANSPARENT);
        if (asks) {
            dc.drawText(width / 2, (height * 0.905).toNumber(), Look.text, word(Rez.Strings.Answer), center);
        } else {
            Look.microphone(dc, width / 2, (height * 0.915).toNumber(), height / 12);
        }
        drawPlace(dc);
    }

    private function drawLine(dc as Dc, text as String, kind as String, left as Number, y as Number) as Void {
        var color = Look.WHITE;
        var font = Look.text;
        switch (kind) {
            case "me": color = Look.WORKS; break;
            case "now": color = Look.DIM; break;
            case "ask": color = Look.ASKS; break;
            case "work": color = Look.WORKS; font = Look.small; break;
            case "tool":
            case "note": color = 0x888888; font = Look.small; break;
            case "screen": font = Look.small; break;
        }
        dc.setColor(color, Graphics.COLOR_TRANSPARENT);
        dc.drawText(left, y, font, text, Graphics.TEXT_JUSTIFY_LEFT);
    }

    private function drawPlace(dc as Dc) as Void {
        var all = _lines.size() * _line;
        if (all <= _room) {
            return;
        }
        var middle = dc.getWidth() / 2;
        var from = 155 + 50.0 * _top / all;
        var part = 50.0 * _room / all;
        dc.setPenWidth(dc.getWidth() / 90);
        dc.setColor(Look.FAINT, Graphics.COLOR_TRANSPARENT);
        dc.drawArc(middle, middle, middle - 6, Graphics.ARC_COUNTER_CLOCKWISE, 155, 205);
        dc.setColor(Look.WHITE, Graphics.COLOR_TRANSPARENT);
        dc.drawArc(middle, middle, middle - 6, Graphics.ARC_COUNTER_CLOCKWISE, from, from + (part < 4 ? 4 : part));
        dc.setPenWidth(1);
    }

    //! START: the answers of a question, else the microphone.
    function act() as Void {
        var asks = question();
        if (asks == null) {
            listen();
            return;
        }
        var choices = asks["choices"] as Array;
        var rows = [] as Array<Row>;
        for (var i = 0; i < choices.size(); i += 1) {
            rows.add(new Row([asks["id"], i, i.equals(asks["writes"])], choices[i] as String, "", Look.ASKS));
        }
        choose(word(Rez.Strings.Answer), rows, method(:onChoice));
    }

    function onChoice(choice as Array) as Void {
        answer(choice[0] as String, choice[1] as Number);
        if (choice[2] == true) {
            listen();
        }
    }

    function answer(id as String, to as Number) as Void {
        send({ "do" => "answer", "pane" => _pane, "ask" => id, "to" => to });
    }

    function listen() as Void {
        if (Storage.getValue("speech") == false) {
            WatchUi.showToast(word(Rez.Strings.NoSpeech), null);
            write();
            return;
        }
        var view = new EarView(method(:say));
        WatchUi.pushView(view, new EarDelegate(view), WatchUi.SLIDE_LEFT);
    }

    function write() as Void {
        WatchUi.pushView(new WatchUi.TextPicker(""), new WriteDelegate(method(:say)), WatchUi.SLIDE_LEFT);
    }

    function say(text as String) as Void {
        _follows = true;
        // The agent has it only later, but the user sees it now.
        _talk = _talk.slice(0, null);
        _talk.add(["me", text]);
        _changed = true;
        send({ "do" => "say", "pane" => _pane, "text" => text });
    }

    function onDone(code as Number, data as Dictionary or String or Null) as Void {
        _sends = false;
        if (code != 200) {
            told(code, data);
            return;
        }
        buzz(false);
        _sent = System.getTimer() + 2000;
        _timer.start(method(:onSentShown), 2050, false);
        WatchUi.requestUpdate();
    }

    function onSentShown() as Void {
        WatchUi.requestUpdate();
    }

    //! UP held: all else that the user can do here.
    function more() as Void {
        var rows = [new Row(:listen, word(Rez.Strings.Dictate), "", Look.WHITE),
            new Row(:write, word(Rez.Strings.Write), "", Look.WHITE)] as Array<Row>;
        if (_terminal) {
            rows.add(new Row(:keys, word(Rez.Strings.Keys), "", Look.WHITE));
        } else {
            var texts = [Rez.Strings.Continue, Rez.Strings.Yes, Rez.Strings.No, Rez.Strings.Commit] as Array<ResourceId>;
            for (var i = 0; i < texts.size(); i += 1) {
                rows.add(new Row(word(texts[i]), word(texts[i]), "", Look.WORKS));
            }
            rows.add(new Row(:now, word(Rez.Strings.ReadNow), "", Look.DONE));
            rows.add(new Row(:stop, word(Rez.Strings.Stop), "", Look.ERROR));
            rows.add(new Row(:terminal, word(Rez.Strings.Terminal), "", Look.FAINT));
            rows.add(new Row(:older, word(Rez.Strings.Older), "", Look.FAINT));
        }
        choose(_name, rows, method(:onMore));
    }

    function onMore(id as Object) as Void {
        if (id instanceof String) {
            say(id);
            return;
        }
        switch (id) {
            case :listen: listen(); break;
            case :write: write(); break;
            case :now: send({ "do" => "now", "pane" => _pane }); break;
            case :stop: press("esc"); break;
            case :terminal:
                var view = new TalkView(_pane, _name, true);
                WatchUi.pushView(view, new TalkDelegate(view), WatchUi.SLIDE_LEFT);
                break;
            case :older:
                _size = 9000;
                _poll.set("size", _size);
                _poll.set("items", 0);
                _poll.set("seen", 0);
                _follows = false;
                break;
            case :keys:
                var rows = [] as Array<Row>;
                var keys = ["enter", "esc", "up", "down", "tab", "backspace", "left", "right", "ctrl_c", "ctrl_d", "ctrl_r", "ctrl_z"];
                var names = ["Enter", "Esc", "↑", "↓", "Tab", "Backspace", "←", "→", "Ctrl C", "Ctrl D", "Ctrl R", "Ctrl Z"];
                for (var i = 0; i < keys.size(); i += 1) {
                    rows.add(new Row(keys[i], names[i], "", Look.WHITE));
                }
                choose(word(Rez.Strings.Keys), rows, method(:press));
                break;
        }
    }

    function press(key as String) as Void {
        send({ "do" => "key", "pane" => _pane, "key" => key });
    }
}

class TalkDelegate extends WatchUi.BehaviorDelegate {
    private var _view as TalkView;

    function initialize(view as TalkView) {
        BehaviorDelegate.initialize();
        _view = view;
    }

    function onKey(event as KeyEvent) as Boolean {
        switch (event.getKey()) {
            case WatchUi.KEY_ENTER: _view.act(); return true;
            case WatchUi.KEY_UP: _view.page(-1); return true;
            case WatchUi.KEY_DOWN: _view.page(1); return true;
        }
        return false;
    }

    function onMenu() as Boolean {
        _view.more();
        return true;
    }

    //! The lower edge is the button; a long press anywhere is the menu.
    function onTap(event as ClickEvent) as Boolean {
        if (event.getCoordinates()[1] > System.getDeviceSettings().screenHeight * 0.82) {
            _view.act();
        }
        return true;
    }

    function onHold(event as ClickEvent) as Boolean {
        _view.more();
        return true;
    }

    function onDrag(event as DragEvent) as Boolean {
        _view.drag(event);
        return true;
    }

    function onNextPage() as Boolean {
        return false;
    }

    function onPreviousPage() as Boolean {
        return false;
    }
}
