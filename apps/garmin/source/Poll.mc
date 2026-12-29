import Toybox.Communications;
import Toybox.Lang;
import Toybox.Timer;

//! Asks the same question again and again while a view shows. The server answers when there is
//! news, so a change is here at once and the radio is quiet between.
class Poll {
    //! The one of the view that shows, and how many things the user did are on their way.
    static var current as Poll? = null;
    static var acts as Number = 0;
    private const WAIT = 15;
    private var _path as String;
    private var _parameters as Dictionary;
    private var _news as Method;
    private var _asked as Request? = null;
    private var _timer as Timer.Timer = new Timer.Timer();
    private var _failures as Number = 0;
    private var _wait as Number = WAIT;

    //! `news` gets the code and the answer: 200 and new data, or an error that lasts.
    function initialize(path as String, parameters as Dictionary, news as Method) {
        _path = path;
        _parameters = parameters;
        _news = news;
    }

    function set(key as String, value as Object) as Void {
        _parameters[key] = value;
    }

    function start() as Void {
        pause();
        current = self;
        if (acts == 0) {
            ask();
        }
    }

    function stop() as Void {
        pause();
        if (current == self) {
            current = null;
        }
    }

    function pause() as Void {
        _timer.stop();
        if (_asked != null) {
            _asked.ended = true;
            _asked = null;
            // This cancels all, so not while something of the user is on its way.
            if (acts == 0) {
                Communications.cancelAllRequests();
            }
        }
    }

    function ask() as Void {
        // The first question gets its answer at once.
        _parameters["wait"] = _parameters["seen"] == null ? 0 : _wait;
        var request = new Request(self);
        _asked = request;
        Net.get(_path, _parameters, request.method(:onAnswer));
    }

    function answered(code as Number, data as Dictionary or String or Null) as Void {
        _asked = null;
        if (code == 200 && data instanceof Dictionary) {
            _failures = 0;
            var seen = data["seen"];
            var old = _parameters["seen"];
            if (seen != null) {
                _parameters["seen"] = seen;
            }
            if (old == null || !old.equals(seen)) {
                _news.invoke(code, data);
            }
            // Not at once: several changes often come together.
            _timer.start(method(:ask), 250, false);
            return;
        }
        _failures += 1;
        if (code == Communications.NETWORK_REQUEST_TIMED_OUT || code == Communications.BLE_SERVER_TIMEOUT
            || code == Communications.BLE_HOST_TIMEOUT) {
            // This phone does not wait so long.
            _wait = _wait > 5 ? 5 : 0;
        }
        if (_failures > 1 || code >= 400) {
            _news.invoke(code, data);
        }
        _timer.start(method(:ask), _failures > 4 ? 10000 : 1500 * _failures, false);
    }
}

//! One question, so that the answer to an old one is not taken for a new one.
class Request {
    var ended as Boolean = false;
    private var _poll as Poll;

    function initialize(poll as Poll) {
        _poll = poll;
    }

    function onAnswer(code as Number, data as Dictionary or String or Null) as Void {
        if (!ended) {
            _poll.answered(code, data);
        }
    }
}

//! Something that the user did. The view asks for news again when it is there.
class Act {
    private var _done as Method;

    function initialize(done as Method) {
        _done = done;
        var poll = Poll.current;
        if (poll != null) {
            poll.pause();
        }
        Poll.acts += 1;
    }

    function onAnswer(code as Number, data as Dictionary or String or Null) as Void {
        Poll.acts -= 1;
        _done.invoke(code, data);
        var poll = Poll.current;
        if (poll != null) {
            poll.start();
        }
    }
}
