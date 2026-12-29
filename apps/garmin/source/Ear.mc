import Toybox.Audio;
import Toybox.Audio.Capture;
import Toybox.Graphics;
import Toybox.Lang;
import Toybox.Math;
import Toybox.System;
import Toybox.Timer;
import Toybox.WatchUi;

//! Dictation: records, sends the sound in parts while the user speaks, shows the words, and
//! gives them on after START.
class EarView extends WatchUi.View {
    //! The user can speak for this many seconds.
    private const LONGEST = 60;
    private var _done as Method;
    private var _state as Symbol = :starts;
    private var _problem as String = "";
    private var _text as String = "";
    private var _timer as Timer.Timer = new Timer.Timer();
    private var _ticks as Number = 0;
    private var _id as String = "";
    //! The parts that are not sent yet, and the newest one, which can be the last.
    private var _parts as Array<ByteArray> = [] as Array<ByteArray>;
    private var _newest as ByteArray? = null;
    private var _number as Number = 0;
    private var _ended as Boolean = false;
    private var _sends as Boolean = false;
    private var _failures as Number = 0;

    function initialize(done as Method) {
        View.initialize();
        _done = done;
    }

    function onShow() as Void {
        if (_state == :starts) {
            listen();
        }
    }

    function onHide() as Void {
        _timer.stop();
        if (_state == :listens) {
            _state = :ended;
            Capture.stop();
        }
    }

    function listen() as Void {
        _id = System.getTimer().toString() + "-" + Math.rand().abs();
        _parts = [] as Array<ByteArray>;
        _newest = null;
        _number = 0;
        _ended = false;
        _failures = 0;
        _ticks = 0;
        _text = "";
        // Opus is a tenth of the size. The radio of the watch is slow.
        var formats = [
            { :containerFormat => Audio.CONTAINER_OGG, :codec => Audio.CODEC_OPUS, :frequency => Audio.FREQ_16_KHZ, :channels => Audio.CHANNEL_MONO },
            { :containerFormat => Audio.CONTAINER_WAV, :codec => Audio.CODEC_LPCM, :frequency => Audio.FREQ_16_KHZ, :channels => Audio.CHANNEL_MONO }
        ] as Array<Audio.AudioFormat>;
        for (var i = 0; i < formats.size(); i += 1) {
            if (!Capture.isFormatSupported(formats[i])) {
                continue;
            }
            try {
                Capture.initializeAudioCapture(self as Capture.Callbacks, {
                    :format => formats[i],
                    :windowSize => i == 0 ? 6000 : 32000,
                    :windowFilledBehavior => Capture.WINDOW_FILLED_CONTINUE
                });
                Capture.start();
                _state = :listens;
                buzz(false);
                _timer.start(method(:onTick), 100, true);
                WatchUi.requestUpdate();
                return;
            } catch (error) {
                System.println("capture: " + error.getErrorMessage());
            }
        }
        fail(word(Rez.Strings.Microphone));
    }

    function onTick() as Void {
        _ticks += 1;
        if (_state == :listens && _ticks >= LONGEST * 10) {
            finish();
        }
        WatchUi.requestUpdate();
    }

    function finish() as Void {
        if (_state == :listens) {
            _state = :recognizes;
            buzz(false);
            Capture.stop();
        }
    }

    function onData(data as ByteArray) as Void {
        if (_newest != null) {
            _parts.add(_newest);
        }
        _newest = data;
        send();
    }

    function onError(error as Capture.Error) as Void {
        System.println("capture error " + error);
        if (_state != :ended) {
            fail(word(Rez.Strings.Microphone));
        }
    }

    function onComplete() as Void {
        _ended = true;
        if (_state != :ended && _newest == null) {
            fail(word(Rez.Strings.Empty));
            return;
        }
        send();
    }

    //! One part at a time: the memory and the queue of the phone are small.
    private function send() as Void {
        if (_sends || _state == :ended || _state == :failed) {
            return;
        }
        var last = _parts.size() == 0;
        if (last && !_ended) {
            return;
        }
        var part = last ? _newest : _parts[0];
        if (part == null) {
            return;
        }
        _sends = true;
        Net.sound(_id, _number, last, part, method(:onSent));
    }

    function onSent(code as Number, data as Dictionary or String or Null) as Void {
        _sends = false;
        if (_state == :ended || _state == :failed) {
            return;
        }
        if (code != 200) {
            _failures += 1;
            if (_failures > 3 || code == 501 || code == 403) {
                fail(word(code == 501 ? Rez.Strings.NoSpeech : Net.problem(code)));
            } else {
                send();
            }
            return;
        }
        _failures = 0;
        _number += 1;
        if (_parts.size() > 0) {
            _parts = _parts.slice(1, null) as Array<ByteArray>;
            send();
            return;
        }
        _newest = null;
        ask();
    }

    private function ask() as Void {
        Net.get("heard", { "id" => _id, "wait" => 8 }, method(:onWords));
    }

    function onWords(code as Number, data as Dictionary or String or Null) as Void {
        if (_state != :recognizes) {
            return;
        }
        var text = data instanceof Dictionary ? data["text"] : null;
        if (code == 200 && text instanceof String) {
            _text = text;
            _state = :heard;
            _timer.stop();
            buzz(false);
        } else if (code == 200 || (code < 0 && _ticks < 1200)) {
            ask();
            return;
        } else {
            fail(word(code == 500 ? Rez.Strings.Empty : Net.problem(code)));
        }
        WatchUi.requestUpdate();
    }

    private function fail(problem as String) as Void {
        _timer.stop();
        if (_state == :listens) {
            _state = :failed;
            Capture.stop();
        }
        _state = :failed;
        _problem = problem;
        buzz(true);
        WatchUi.requestUpdate();
    }

    function act() as Void {
        if (_state == :listens) {
            finish();
        } else if (_state == :heard) {
            WatchUi.popView(WatchUi.SLIDE_RIGHT);
            _done.invoke(_text);
        } else if (_state == :failed) {
            listen();
        }
        WatchUi.requestUpdate();
    }

    function again() as Void {
        if (_state == :heard || _state == :failed) {
            listen();
        }
    }

    function onUpdate(dc as Dc) as Void {
        Look.fonts();
        dc.setColor(Look.WHITE, Graphics.COLOR_BLACK);
        dc.clear();
        if (dc has :setAntiAlias) {
            dc.setAntiAlias(true);
        }
        var middle = dc.getWidth() / 2;
        var height = dc.getHeight();
        var center = Graphics.TEXT_JUSTIFY_CENTER | Graphics.TEXT_JUSTIFY_VCENTER;
        if (_state == :heard) {
            drawWords(dc);
            return;
        }
        var title = _state == :listens ? word(Rez.Strings.Listening) : _state == :recognizes ? word(Rez.Strings.Recognizing) : _problem;
        var color = _state == :listens ? Look.ERROR : _state == :recognizes ? Look.WORKS : Look.FAINT;
        var wave = Math.sin(_ticks * 0.5) * height * 0.018;
        dc.setColor(color, Graphics.COLOR_TRANSPARENT);
        if (_state != :failed) {
            dc.setPenWidth(height / 70);
            dc.drawCircle(middle, middle, (height * 0.2 + wave).toNumber());
            dc.setPenWidth(1);
        }
        dc.fillCircle(middle, middle, (height * 0.155).toNumber());
        dc.setColor(Look.WHITE, Graphics.COLOR_TRANSPARENT);
        Look.microphone(dc, middle, middle, height / 7);
        dc.drawText(middle, (height * 0.2).toNumber(), Look.large, title, center);
        dc.setColor(Look.DIM, Graphics.COLOR_TRANSPARENT);
        if (_state == :listens) {
            var seconds = _ticks / 10;
            dc.drawText(middle, (height * 0.78).toNumber(), Look.large, "0:" + seconds.format("%02d"), center);
            dc.drawText(middle, (height * 0.88).toNumber(), Look.small, word(Rez.Strings.ListeningAbout), center);
        }
        if (_state != :recognizes) {
            Look.button(dc, Look.WHITE);
        }
    }

    //! The words, in the largest font with which all of them fit.
    private function drawWords(dc as Dc) as Void {
        var height = dc.getHeight();
        var middle = dc.getWidth() / 2;
        var fonts = [Look.large, Look.text, Look.small] as Array<FontType>;
        var room = (height * 0.56).toNumber();
        var lines = [] as Array;
        var font = fonts[0];
        for (var i = 0; i < fonts.size(); i += 1) {
            font = fonts[i];
            lines = [] as Array;
            Look.wrap(dc, _text, font, (dc.getWidth() * 0.76).toNumber(), 0, lines);
            if (lines.size() * dc.getFontHeight(font) <= room) {
                break;
            }
        }
        var line = dc.getFontHeight(font);
        var most = room / line;
        var from = lines.size() > most ? lines.size() - most : 0;
        var y = (height * 0.45).toNumber() - (lines.size() - from) * line / 2;
        for (var i = from; i < lines.size(); i += 1) {
            dc.drawText(middle, y + (i - from) * line, font, (lines[i] as Array)[0] as String, Graphics.TEXT_JUSTIFY_CENTER);
        }
        var center = Graphics.TEXT_JUSTIFY_CENTER | Graphics.TEXT_JUSTIFY_VCENTER;
        dc.setColor(Look.DONE, Graphics.COLOR_TRANSPARENT);
        dc.drawText(middle, (height * 0.81).toNumber(), Look.small, word(Rez.Strings.SendAbout), center);
        dc.setColor(Look.DIM, Graphics.COLOR_TRANSPARENT);
        dc.drawText(middle, (height * 0.885).toNumber(), Look.small, word(Rez.Strings.Again), center);
        Look.button(dc, Look.DONE);
    }
}

class EarDelegate extends WatchUi.BehaviorDelegate {
    private var _view as EarView;

    function initialize(view as EarView) {
        BehaviorDelegate.initialize();
        _view = view;
    }

    //! START, or a tap.
    function onSelect() as Boolean {
        _view.act();
        return true;
    }

    function onNextPage() as Boolean {
        _view.again();
        return true;
    }
}
