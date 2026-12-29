import Toybox.Application;
import Toybox.Communications;
import Toybox.Lang;

//! The questions to `/wrist/` of pytty. They go through the phone.
(:background, :glance)
module Net {
    typedef Callback as Method(code as Number, data as Dictionary or String or Null) as Void;

    function server() as String {
        var server = Properties.getValue("server");
        if (!(server instanceof String)) {
            return "";
        }
        var length = server.length();
        while (length > 0 && server.substring(length - 1, length).equals("/")) {
            length -= 1;
        }
        return server.substring(0, length) as String;
    }

    function get(path as String, parameters as Dictionary, done as Method) as Void {
        // Only strings are allowed in an address.
        var strings = {} as Dictionary;
        var keys = parameters.keys();
        for (var i = 0; i < keys.size(); i += 1) {
            strings[keys[i]] = parameters[keys[i]].toString();
        }
        Communications.makeWebRequest(server() + "/wrist/" + path, strings, {
            :method => Communications.HTTP_REQUEST_METHOD_GET,
            :headers => { "X-Pytty" => "wrist" },
            :responseType => Communications.HTTP_RESPONSE_CONTENT_TYPE_JSON
        }, done);
    }

    //! Sends what the user did. The open question of the view waits for this: a phone can handle
    //! the requests of a watch one after the other.
    (:typecheck([disableBackgroundCheck, disableGlanceCheck]))
    function act(message as Dictionary, done as Method) as Void {
        var act = new Act(done);
        Communications.makeWebRequest(server() + "/wrist/do", message, {
            :method => Communications.HTTP_REQUEST_METHOD_POST,
            :headers => { "X-Pytty" => "wrist", "Content-Type" => Communications.REQUEST_CONTENT_TYPE_JSON },
            :responseType => Communications.HTTP_RESPONSE_CONTENT_TYPE_JSON
        }, act.method(:onAnswer));
    }

    (:typecheck([disableBackgroundCheck, disableGlanceCheck]))
    function sound(id as String, part as Number, end as Boolean, data as ByteArray, done as Method) as Void {
        // The parameters cannot be together with a body.
        var query = "?id=" + id + "&part=" + part + (end ? "&end=1" : "");
        Communications.makeWebRequest(server() + "/wrist/hear" + query, null, {
            :method => Communications.HTTP_REQUEST_METHOD_POST,
            :headers => { "X-Pytty" => "wrist", "Content-Type" => "application/octet-stream" },
            :body => data,
            :responseType => Communications.HTTP_RESPONSE_CONTENT_TYPE_JSON
        }, done);
    }

    //! Why a request did not work, for the user.
    function problem(code as Number) as ResourceId {
        if (server().length() == 0) {
            return Rez.Strings.NoServer;
        }
        if (code == Communications.BLE_CONNECTION_UNAVAILABLE) {
            return Rez.Strings.NoPhone;
        }
        return code == 403 ? Rez.Strings.Refused : Rez.Strings.NoAnswer;
    }
}
