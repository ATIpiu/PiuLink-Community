package com.limelight.nvstream.http;

import org.xmlpull.v1.XmlPullParser;
import org.xmlpull.v1.XmlPullParserException;
import org.xmlpull.v1.XmlPullParserFactory;

import java.io.IOException;
import java.io.StringReader;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.LinkedList;

/** Converts the Rust GameStream XML result to the Android application's model. */
final class HostXml {
    private static final int MALFORMED = 0;
    private static final int MISSING = 1;
    private static final int FIELD = 2;
    private static final int APP_LIST = 3;
    private static final int HOST_ERROR = 4;

    static {
        System.loadLibrary("moonlight-core");
    }

    private HostXml() { }

    private static native byte[] nativeParse(byte[] xml, byte[] field);

    private static String text(ByteBuffer buffer) {
        int length = buffer.getInt();
        if (length < 0) return null;
        byte[] utf8 = new byte[length];
        buffer.get(utf8);
        return new String(utf8, StandardCharsets.UTF_8);
    }

    private static String sanitizeXml(String xml) {
        if (xml == null || xml.isEmpty()) return "";
        int start = 0;
        int len = xml.length();
        while (start < len) {
            char c = xml.charAt(start);
            if (c == '\uFEFF' || c <= ' ') {
                start++;
            } else {
                break;
            }
        }
        int firstLt = xml.indexOf('<', start);
        if (firstLt > start) {
            start = firstLt;
        }
        int end = len;
        while (end > start && xml.charAt(end - 1) <= ' ') {
            end--;
        }
        StringBuilder sb = null;
        for (int i = start; i < end; i++) {
            char c = xml.charAt(i);
            boolean illegal = (c < 0x20 && c != '\t' && c != '\n' && c != '\r') || c == '\uFFFE' || c == '\uFFFF';
            if (illegal) {
                if (sb == null) {
                    sb = new StringBuilder(end - start);
                    sb.append(xml, start, i);
                }
            } else if (sb != null) {
                sb.append(c);
            }
        }
        return sb != null ? sb.toString() : xml.substring(start, end);
    }

    private static ByteBuffer parse(String xml, String field) throws XmlPullParserException {
        String cleaned = sanitizeXml(xml);
        byte[] result = nativeParse(cleaned.getBytes(StandardCharsets.UTF_8),
                field == null ? null : field.getBytes(StandardCharsets.UTF_8));
        if (result == null) throw new XmlPullParserException("Host response could not be parsed");
        return ByteBuffer.wrap(result).order(ByteOrder.LITTLE_ENDIAN);
    }

    private static String fallbackPullParseField(String xml, String field, boolean required)
            throws IOException, XmlPullParserException {
        String cleaned = sanitizeXml(xml);
        if (cleaned.isEmpty()) {
            throw new XmlPullParserException("Malformed XML in host response (empty)");
        }
        XmlPullParserFactory factory = XmlPullParserFactory.newInstance();
        factory.setNamespaceAware(false);
        XmlPullParser parser = factory.newPullParser();
        parser.setInput(new StringReader(cleaned));
        int event = parser.getEventType();
        while (event != XmlPullParser.END_DOCUMENT) {
            if (event == XmlPullParser.START_TAG) {
                String tag = parser.getName();
                if ("root".equalsIgnoreCase(tag)) {
                    String statusCode = parser.getAttributeValue(null, "status_code");
                    if (statusCode != null && !"200".equals(statusCode.trim())) {
                        int code = 500;
                        try {
                            code = Integer.parseInt(statusCode.trim());
                        } catch (NumberFormatException ignored) {
                        }
                        String msg = parser.getAttributeValue(null, "status_message");
                        throw new HostHttpResponseException(code, msg != null ? msg : ("HTTP " + code));
                    }
                } else if (field != null && field.equals(tag)) {
                    return parser.nextText();
                }
            }
            event = parser.next();
        }
        if (!required) return null;
        throw new XmlPullParserException("Missing mandatory field in host response: " + field);
    }

    static String field(String xml, String field, boolean required) throws IOException, XmlPullParserException {
        ByteBuffer result = parse(xml, field);
        switch (result.getInt()) {
            case FIELD: return text(result);
            case MISSING:
                if (!required) return null;
                throw new XmlPullParserException("Missing mandatory field in host response: " + field);
            case HOST_ERROR: throw new HostHttpResponseException(result.getInt(), text(result));
            case MALFORMED:
            default:
                try {
                    return fallbackPullParseField(xml, field, required);
                } catch (HostHttpResponseException hostErr) {
                    throw hostErr;
                } catch (Throwable ignored) {
                    throw new XmlPullParserException("Malformed XML in host response");
                }
        }
    }

    static LinkedList<NvApp> apps(String xml) throws IOException, XmlPullParserException {
        ByteBuffer result = parse(xml, null);
        int type = result.getInt();
        if (type == HOST_ERROR) throw new HostHttpResponseException(result.getInt(), text(result));
        if (type != APP_LIST) throw new XmlPullParserException("Malformed application list");
        LinkedList<NvApp> list = new LinkedList<>();
        int count = result.getInt();
        for (int index = 0; index < count; index++) {
            int id = result.getInt();
            boolean hdr = result.getInt() != 0;
            list.add(new NvApp(text(result), id, hdr));
        }
        return list;
    }
}
