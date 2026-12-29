import Toybox.Graphics;
import Toybox.Lang;
import Toybox.WatchUi;

//! The row of pytty in the list of glances: how many agents wait and work.
(:glance)
class PyttyGlance extends WatchUi.GlanceView {
    private var _text as String = "…";
    private var _color as Number = 0xAAAAAA;

    function initialize() {
        GlanceView.initialize();
    }

    function onShow() as Void {
        if (Net.server().length() == 0) {
            _text = WatchUi.loadResource(Rez.Strings.NoServer) as String;
        } else {
            Net.get("agents", {}, method(:onList));
        }
    }

    function onList(code as Number, data as Dictionary or String or Null) as Void {
        if (code != 200 || !(data instanceof Dictionary)) {
            _text = WatchUi.loadResource(Net.problem(code)) as String;
            WatchUi.requestUpdate();
            return;
        }
        var agents = data["agents"] as Array;
        var waits = 0;
        var works = 0;
        for (var i = 0; i < agents.size(); i += 1) {
            var state = (agents[i] as Array)[3] as Object;
            if (state.equals("blocked") || state.equals("done") || state.equals("error")) {
                waits += 1;
            } else if (state.equals("working")) {
                works += 1;
            }
        }
        if (waits > 0) {
            _text = waits + " " + WatchUi.loadResource(Rez.Strings.Waiting);
            _color = 0xFFAA00;
        } else if (works > 0) {
            _text = works + " " + WatchUi.loadResource(Rez.Strings.Working);
            _color = 0x55AAFF;
        } else {
            _text = WatchUi.loadResource(Rez.Strings.Quiet) as String;
            _color = 0xAAAAAA;
        }
        WatchUi.requestUpdate();
    }

    function onUpdate(dc as Dc) as Void {
        dc.setColor(Graphics.COLOR_WHITE, Graphics.COLOR_TRANSPARENT);
        var middle = dc.getHeight() / 2;
        var line = dc.getFontHeight(Graphics.FONT_GLANCE);
        dc.drawText(0, middle - line, Graphics.FONT_GLANCE, "PyTTY", Graphics.TEXT_JUSTIFY_LEFT);
        dc.setColor(_color, Graphics.COLOR_TRANSPARENT);
        dc.drawText(0, middle, Graphics.FONT_GLANCE, _text, Graphics.TEXT_JUSTIFY_LEFT);
    }
}
