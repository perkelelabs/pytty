import Toybox.Graphics;
import Toybox.Lang;
import Toybox.Math;
import Toybox.System;

//! Colours, fonts and text for a round screen.
module Look {
    const WHITE = 0xFFFFFF;
    const DIM = 0xAAAAAA;
    const FAINT = 0x555555;
    const ASKS = 0xFFAA00;
    const DONE = 0x55FF55;
    const WORKS = 0x55AAFF;
    const ERROR = 0xFF5555;

    var large as FontType = Graphics.FONT_TINY;
    var text as FontType = Graphics.FONT_XTINY;
    var small as FontType = Graphics.FONT_XTINY;
    var _ready as Boolean = false;

    function fonts() as Void {
        if (_ready) {
            return;
        }
        _ready = true;
        var height = System.getDeviceSettings().screenHeight;
        large = font(height * 0.078, large);
        text = font(height * 0.068, text);
        small = font(height * 0.056, small);
    }

    function font(size as Float, other as FontType) as FontType {
        var font = Graphics.getVectorFont({ :face => ["RobotoCondensedRegular", "RobotoRegular"], :size => size.toNumber() });
        return font == null ? other : font;
    }

    function color(state as String?) as Number {
        if (state == null) {
            return FAINT;
        }
        switch (state) {
            case "blocked": return ASKS;
            case "done": return DONE;
            case "working": return WORKS;
            case "error": return ERROR;
        }
        return FAINT;
    }

    //! How many characters of `text` fit, at the end of a word when there is one.
    function fits(dc as Dc, text as String, font as FontType, width as Number) as Number {
        var length = text.length();
        var low = 1;
        // No line has more characters than this.
        var high = 4 * width / dc.getFontHeight(font);
        if (high > length) {
            high = length;
        }
        if (high <= 1) {
            return length < 1 ? length : 1;
        }
        while (low < high) {
            var middle = (low + high + 1) / 2;
            if (dc.getTextWidthInPixels(text.substring(0, middle) as String, font) <= width) {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        if (low == length) {
            return low;
        }
        var chars = (text.substring(0, low + 1) as String).toCharArray();
        for (var at = low; at > low / 3; at -= 1) {
            if (chars[at] == ' ') {
                return at;
            }
        }
        return low;
    }

    //! Adds the lines of `text` to `lines`, each as `[text, kind]`.
    function wrap(dc as Dc, text as String, font as FontType, width as Number, kind as Object, lines as Array) as Void {
        var rest = text as String?;
        while (rest != null) {
            var end = rest.find("\n");
            var part = (end == null ? rest : rest.substring(0, end)) as String;
            rest = end == null ? null : rest.substring(end + 1, rest.length());
            if (part.length() == 0) {
                lines.add(["", kind]);
            }
            while (part.length() > 0) {
                var count = fits(dc, part, font, width);
                lines.add([part.substring(0, count), kind]);
                var length = part.length();
                while (count < length && (part.substring(count, count + 1) as String).equals(" ")) {
                    count += 1;
                }
                part = part.substring(count, length) as String;
            }
        }
    }

    //! One line that ends with a sign when it is too long.
    function short(dc as Dc, text as String, font as FontType, width as Number) as String {
        if (dc.getTextWidthInPixels(text, font) <= width) {
            return text;
        }
        return text.substring(0, fits(dc, text, font, width - dc.getTextWidthInPixels("…", font))) + "…";
    }

    //! The width of the round screen at `y`, without a small margin.
    function chord(dc as Dc, y as Number) as Number {
        var radius = dc.getWidth() / 2.0;
        var away = y - radius;
        var half = radius * radius - away * away;
        return half <= 0 ? 0 : (2 * Math.sqrt(half) * 0.94).toNumber();
    }

    //! The mark next to the START button, in the colour of what it does.
    function button(dc as Dc, color as Number) as Void {
        var middle = dc.getWidth() / 2;
        dc.setPenWidth(dc.getWidth() / 50);
        dc.setColor(color, Graphics.COLOR_TRANSPARENT);
        dc.drawArc(middle, middle, middle - dc.getWidth() / 60, Graphics.ARC_COUNTER_CLOCKWISE, 22, 38);
        dc.setPenWidth(1);
    }

    //! A microphone around a point; `size` is its height.
    function microphone(dc as Dc, x as Number, y as Number, size as Number) as Void {
        var width = size * 2 / 5;
        dc.fillRoundedRectangle(x - width / 2, y - size / 2, width, size * 3 / 5, width / 2);
        dc.setPenWidth(size / 12 + 1);
        dc.drawArc(x, y - size / 12, size * 7 / 20, Graphics.ARC_COUNTER_CLOCKWISE, 180, 360);
        dc.drawLine(x, y + size * 3 / 10, x, y + size / 2);
        dc.setPenWidth(1);
    }
}
