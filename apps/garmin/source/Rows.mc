import Toybox.Graphics;
import Toybox.Lang;
import Toybox.Timer;
import Toybox.WatchUi;

//! A row of a list: `id` is for the one who made it.
class Row {
    var id as Object;
    var name as String;
    var about as String;
    var color as Number;

    function initialize(id as Object, name as String, about as String, color as Number) {
        self.id = id;
        self.name = name;
        self.about = about;
        self.color = color;
    }
}

//! A list with the chosen row in the middle, for the buttons and for a finger.
class RowsView extends WatchUi.View {
    protected var _rows as Array<Row> = [] as Array<Row>;
    protected var _title as String;
    //! The place of the chosen row, and where the list is on its way there.
    protected var _at as Number = 0;
    private var _shown as Float = 0.0;
    private var _drag as Number? = null;
    private var _dragged as Float = 0.0;
    private var _step as Number = 100;
    private var _timer as Timer.Timer = new Timer.Timer();
    private var _moves as Boolean = false;

    function initialize(title as String, rows as Array<Row>) {
        View.initialize();
        _title = title;
        _rows = rows;
    }

    //! The user takes a row.
    function onRow(row as Row) as Void {
    }

    function onHide() as Void {
        _timer.stop();
        _moves = false;
        _shown = _at.toFloat();
    }

    function select() as Void {
        if (_at < _rows.size()) {
            onRow(_rows[_at]);
        }
    }

    function move(by as Number) as Void {
        var count = _rows.size();
        if (count == 0) {
            return;
        }
        // Around the end, as in the lists of the watch.
        if (_at + by < 0 || _at + by >= count) {
            _at = by < 0 ? count - 1 : 0;
            _shown = _at.toFloat();
            WatchUi.requestUpdate();
            return;
        }
        _at += by;
        glide();
    }

    //! Shows the chosen row at once.
    protected function jump() as Void {
        _shown = _at.toFloat();
        WatchUi.requestUpdate();
    }

    //! Whether the view has a step back of its own.
    function back() as Boolean {
        return false;
    }

    private function glide() as Void {
        if (!_moves) {
            _moves = true;
            _timer.start(method(:onTick), 50, true);
        }
        WatchUi.requestUpdate();
    }

    function onTick() as Void {
        var left = _at - _shown;
        if (left.abs() < 0.02) {
            _shown = _at.toFloat();
            _timer.stop();
            _moves = false;
        } else {
            _shown += left * 0.45;
        }
        WatchUi.requestUpdate();
    }

    function tap(y as Number, height as Number) as Void {
        var at = Math.round(_shown + (y - height / 2).toFloat() / _step).toNumber();
        if (at >= 0 && at < _rows.size()) {
            _at = at;
            _shown = at.toFloat();
            WatchUi.requestUpdate();
            onRow(_rows[at]);
        }
    }

    function drag(event as DragEvent) as Void {
        var y = event.getCoordinates()[1];
        if (event.getType() == WatchUi.DRAG_TYPE_START || _drag == null) {
            _drag = y;
            _dragged = _shown;
        }
        _shown = _dragged + ((_drag as Number) - y).toFloat() / _step;
        var last = _rows.size() - 1;
        _shown = _shown < 0 ? 0.0 : _shown > last ? last.toFloat() : _shown;
        _at = Math.round(_shown).toNumber();
        if (event.getType() == WatchUi.DRAG_TYPE_STOP) {
            _drag = null;
            glide();
        }
        WatchUi.requestUpdate();
    }

    function onUpdate(dc as Dc) as Void {
        Look.fonts();
        dc.setColor(Look.WHITE, Graphics.COLOR_BLACK);
        dc.clear();
        if (Graphics has :setAntiAlias) {
            dc.setAntiAlias(true);
        }
        var height = dc.getHeight();
        var middle = height / 2;
        _step = (height * 0.235).toNumber();
        var first = Math.floor(_shown).toNumber() - 2;
        for (var i = first < 0 ? 0 : first; i < _rows.size() && i < first + 6; i += 1) {
            var y = middle + ((i - _shown) * _step).toNumber();
            if (y > -_step && y < height + _step) {
                drawRow(dc, _rows[i], y, i == _at);
            }
        }
        if (_shown < 0.6) {
            var y = (height * 0.12).toNumber() - (_shown * _step).toNumber();
            dc.setColor(Look.DIM, Graphics.COLOR_TRANSPARENT);
            dc.drawText(dc.getWidth() / 2, y, Look.small, _title, Graphics.TEXT_JUSTIFY_CENTER | Graphics.TEXT_JUSTIFY_VCENTER);
        }
        if (_rows.size() > 0) {
            Look.button(dc, Look.WHITE);
        }
        drawPlace(dc);
    }

    private function drawRow(dc as Dc, row as Row, y as Number, chosen as Boolean) as Void {
        var width = dc.getWidth();
        var left = (width * 0.17).toNumber();
        var away = (y - dc.getHeight() / 2).abs();
        // The upper or lower edge of the text is the narrowest place.
        var room = Look.chord(dc, dc.getHeight() / 2 + away + _step / 4);
        var margin = (width - room) / 2;
        if (margin > left) {
            left = margin;
        }
        var most = width - left - (width * 0.09).toNumber();
        if (most > width - margin - left) {
            most = width - margin - left;
        }
        if (most < width / 8) {
            return;
        }
        var font = chosen ? Look.large : Look.text;
        var name = [] as Array;
        Look.wrap(dc, row.name, font, most, 0, name);
        // Two lines for a long name of the chosen row, when nothing else needs the place.
        var two = chosen && row.about.length() == 0 && name.size() > 1;
        dc.setColor(row.color, Graphics.COLOR_TRANSPARENT);
        dc.fillCircle(left - (width * 0.045).toNumber(), y, chosen ? width / 60 : width / 80);
        dc.setColor(chosen ? Look.WHITE : Look.DIM, Graphics.COLOR_TRANSPARENT);
        var align = Graphics.TEXT_JUSTIFY_LEFT | Graphics.TEXT_JUSTIFY_VCENTER;
        var line = dc.getFontHeight(font) * 9 / 10;
        if (two) {
            var second = (name[1] as Array)[0] as String;
            if (name.size() > 2) {
                second = Look.short(dc, second + " " + (name[2] as Array)[0], font, most);
            }
            dc.drawText(left, y - line / 2, font, (name[0] as Array)[0] as String, align);
            dc.drawText(left, y + line / 2, font, second, align);
            return;
        }
        var above = row.about.length() == 0 ? 0 : line * 2 / 5;
        dc.drawText(left, y - above, font, Look.short(dc, row.name, font, most), align);
        if (above > 0) {
            dc.setColor(chosen ? Look.DIM : Look.FAINT, Graphics.COLOR_TRANSPARENT);
            dc.drawText(left, y + line / 2, Look.small, Look.short(dc, row.about, Look.small, most), align);
        }
    }

    //! Where the list is, at the left edge.
    private function drawPlace(dc as Dc) as Void {
        var count = _rows.size();
        if (count < 4) {
            return;
        }
        var middle = dc.getWidth() / 2;
        var part = 50.0 / count;
        var from = 155 + _shown * part;
        dc.setPenWidth(dc.getWidth() / 90);
        dc.setColor(Look.FAINT, Graphics.COLOR_TRANSPARENT);
        dc.drawArc(middle, middle, middle - 6, Graphics.ARC_COUNTER_CLOCKWISE, 155, 205);
        dc.setColor(Look.WHITE, Graphics.COLOR_TRANSPARENT);
        dc.drawArc(middle, middle, middle - 6, Graphics.ARC_COUNTER_CLOCKWISE, from, from + (part < 5 ? 5 : part));
        dc.setPenWidth(1);
    }
}

class RowsDelegate extends WatchUi.BehaviorDelegate {
    private var _view as RowsView;

    function initialize(view as RowsView) {
        BehaviorDelegate.initialize();
        _view = view;
    }

    function onKey(event as KeyEvent) as Boolean {
        switch (event.getKey()) {
            case WatchUi.KEY_ENTER: _view.select(); return true;
            case WatchUi.KEY_UP: _view.move(-1); return true;
            case WatchUi.KEY_DOWN: _view.move(1); return true;
        }
        return false;
    }

    function onBack() as Boolean {
        return _view.back();
    }

    function onTap(event as ClickEvent) as Boolean {
        _view.tap(event.getCoordinates()[1], System.getDeviceSettings().screenHeight);
        return true;
    }

    function onDrag(event as DragEvent) as Boolean {
        _view.drag(event);
        return true;
    }

    //! A finger does these through `onDrag`, and the buttons through `onKey`.
    function onNextPage() as Boolean {
        return false;
    }

    function onPreviousPage() as Boolean {
        return false;
    }
}

//! A list that gives the chosen row to a method and goes.
class ChooseView extends RowsView {
    private var _done as Method;

    function initialize(title as String, rows as Array<Row>, done as Method) {
        RowsView.initialize(title, rows);
        _done = done;
    }

    function onRow(row as Row) as Void {
        WatchUi.popView(WatchUi.SLIDE_RIGHT);
        _done.invoke(row.id);
    }
}

function choose(title as String, rows as Array<Row>, done as Method) as Void {
    var view = new ChooseView(title, rows, done);
    WatchUi.pushView(view, new RowsDelegate(view), WatchUi.SLIDE_LEFT);
}

function word(id as ResourceId) as String {
    return WatchUi.loadResource(id) as String;
}
