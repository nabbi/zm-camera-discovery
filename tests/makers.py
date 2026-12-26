"""Simulated cameras that lab.sh's simulator lacks. One process, one address per device.

This machine must hold the addresses already. Run by makers.sh, which says what each should give:
  10.50.1.11   SADP, asked by multicast only; not set up yet
  10.50.1.12   DHIP, asked directly only
  10.50.1.13   an ESP32 camera: gzipped page on 80, motion JPEG on 81
  10.50.1.14   motion JPEG on 8081, nothing else
  10.50.1.15   an ordinary web server
  10.50.1.16   SADP, asked by broadcast only
  10.50.1.17   Dahua's old protocol, port 5050
  10.50.1.18   Reolink, answers to port 3000
  10.50.1.19   XMeye, answers to port 34569
  10.50.1.20   an older Hanwha camera, answers to port 7711
  10.50.1.21   a newer one, no password yet
  10.50.1.22   TP-Link Tapo
  10.50.1.23   a TP-Link plug
  10.50.1.24   HomeKit camera, over mDNS
  10.50.1.25   RTSP on port 7555, which only mDNS names
  10.50.1.26   an Axis camera, by its UPnP description
  10.50.1.27   a UPnP media server
  10.50.1.28   TP-Link Kasa
  10.50.1.29   PPPP
  10.50.17.16  mjpg-streamer, in a later block of a large network
  10.51.0.18   Reolink on the scanner's second network
  192.168.1.64 SADP, with an address of another network

A device answers only a question that is right to the byte. Any other datagram is printed as "BAD".
"""
import base64, gzip, json, socket, struct, threading, zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from xml.etree import ElementTree

FRAMES = ("multipart/x-mixed-replace;boundary=x", b"--x\r\nContent-Type: image/jpeg\r\n\r\n", {})
BROADCAST = "255.255.255.255"


def html(title, **headers):
    return "text/html", f"<html><title>{title}</title></html>".encode(), headers


def web(ip, port, pages, server="test"):
    class Handler(BaseHTTPRequestHandler):
        def version_string(self):
            return server

        def do_GET(self):
            if self.path not in pages:
                return self.send_error(404)
            kind, body, headers = pages[self.path]
            self.send_response(200)
            self.send_header("Content-Type", kind)
            for k, v in headers.items():
                self.send_header(k, v)
            self.end_headers()
            self.wfile.write(body)
            while kind == FRAMES[0]:
                self.wfile.write(b"x" * 1000 + b"\r\n" + body)

        def log_message(self, *_):
            pass

    server_ = ThreadingHTTPServer((ip, port), Handler)
    server_.handle_error = lambda *_: None
    threading.Thread(target=server_.serve_forever).start()


def rtsp(ip, port):
    sdp = b"v=0\r\nm=video 0 RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\n"
    server = socket.create_server((ip, port))

    def talk(tcp):
        with tcp, tcp.makefile("rb") as lines:
            while first := lines.readline():
                head = {}
                while (line := lines.readline().strip()):
                    k, _, v = line.decode().partition(":")
                    head[k.lower()] = v.strip()
                body = sdp if first.startswith(b"DESCRIBE") else b""
                tcp.sendall(
                    b"RTSP/1.0 200 OK\r\nCSeq: %s\r\nContent-Length: %d\r\n\r\n%s"
                    % (head.get("cseq", "0").encode(), len(body), body)
                )

    def run():
        while True:
            threading.Thread(target=lambda c=server.accept()[0]: ignore(talk, c)).start()

    threading.Thread(target=run).start()


def ignore(f, *args):
    try:
        f(*args)
    except (OSError, ValueError):
        pass


def udp(ip, port, answer, asked="broadcast", reply_port=None):
    """`asked`: "broadcast", "direct", or the address of a group. Only that reaches the device.
    An answer of None means the question was for another kind of device."""
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    dev = "cam1" if ip.startswith("10.51.") else "cam0"
    s.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, dev.encode())
    s.bind(({"broadcast": BROADCAST, "direct": ip}.get(asked, asked), port))
    if asked not in ("broadcast", "direct"):
        index = socket.if_nametoindex(dev)
        member = struct.pack("4s4si", socket.inet_aton(asked), socket.inet_aton(ip), index)
        s.setsockopt(socket.IPPROTO_IP, socket.IP_ADD_MEMBERSHIP, member)
    out = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    out.bind((ip, 0))

    def run():
        while True:
            data, who = s.recvfrom(4096)
            try:
                reply = answer(data)
            except Exception as e:
                print(f"BAD question for {ip}:{port}: {e!r}: {data[:60]!r}", flush=True)
                continue
            if reply:
                out.sendto(reply, (who[0], reply_port or who[1]))

    threading.Thread(target=run).start()


def expect(got, want, what):
    if got != want:
        raise ValueError(f"{what} is {got!r}, not {want!r}")


def pad(text, size):
    data = text.encode()
    return data + bytes(size - len(data))


def sadp(model, activated):
    def answer(data):
        root = ElementTree.fromstring(data)
        expect(root.tag, "Probe", "root")
        expect(root.findtext("Types"), "inquiry", "Types")
        expect(len(root.findtext("Uuid")), 36, "length of Uuid")
        return (
            '<?xml version="1.0" encoding="UTF-8"?>\r\n<ProbeMatch><Types>inquiry</Types>'
            f"<DeviceDescription>{model}</DeviceDescription><DeviceSN>DS1</DeviceSN><HttpPort>80</HttpPort>"
            f"<SoftwareVersion>V5.4.5</SoftwareVersion><Activated>{activated}</Activated></ProbeMatch>"
        ).encode()

    return answer


def dhip(data):
    size, magic, zero, n, zero2, n2, zero3 = struct.unpack("<I4sQIIII", data[:32])
    expect((size, magic, zero, zero2, zero3), (32, b"DHIP", 0, 0, 0), "header")
    expect((n, n2), (len(data) - 32,) * 2, "lengths")
    expect(json.loads(data[32:]), {"method": "DHDiscover.search", "params": {"mac": "", "uni": 1}}, "body")
    info = {"DeviceType": "IPC-HFW1230S", "SerialNo": "4M", "Version": "2.8", "HttpPort": 80}
    body = json.dumps({"method": "client.notifyDevInfo", "params": {"deviceInfo": info}}).encode() + b"\n\0"
    return struct.pack("<I4sQIIII", 32, b"DHIP", 0, len(body), 0, len(body), 0) + body


def dahua(data):
    expect(data, bytes.fromhex("a3010001" + "00" * 12 + "02" + "00" * 15), "question")
    second = b"9c:14:63:00:00:17" + b"IPC-HF3100N"
    third = b"SerialNo:OLD17\r\n"
    fixed = bytearray(0x78)
    fixed[0], fixed[2], fixed[4], fixed[0x10] = 0xB3, len(second), 0x58, 2
    fixed[0x14:0x16] = struct.pack("<H", len(third))
    fixed[0x28:0x38] = pad("IPC", 16)
    fixed[0x38:0x3C] = socket.inet_aton("10.50.1.17")
    return bytes(fixed) + second + third


def reolink(ip, name, uid):
    def answer(data):
        expect(data, bytes.fromhex("aaaa0000"), "question")
        m = bytearray(388)
        m[58:61] = b"IPC"
        m[80:86] = bytes.fromhex("ec71db000018")
        m[104:108] = data
        m[108:124] = pad(ip, 16)
        m[128:132] = bytes.fromhex("28230000")
        m[132:164] = pad(name, 32)
        m[164:182] = pad("ec:71:db:00:00:18", 18)
        m[228:260] = pad(uid, 32)
        return bytes(m)

    return answer


def xmeye(data):
    expect(data, bytes.fromhex("ff" + "00" * 13 + "fa05" + "00" * 4), "question")
    info = {"HostIP": "0x1301320A", "HostName": "LocalHost", "HttpPort": 80, "TCPPort": 34567}
    info |= {"MAC": "00:12:16:00:00:19", "SN": "xm19", "Version": "4.02"}
    body = json.dumps({"NetWork.NetCommon": info, "Ret": 100, "SessionID": "0x0"}).encode() + b"\n\0"
    return struct.pack("<BBHIIHHI", 0xFF, 1, 0, 0, 0, 0, 1531, len(body)) + body


def hanwha(new, ip, model):
    """Either kind of camera hears both questions and answers its own."""
    size, kind, reply = (334, 6, 12) if new else (262, 1, 11)

    def answer(data):
        expect(len(data), {1: 262, 6: 334}.get(data[0]), f"length of question {data[0]}")
        expect(any(data[19:]), False, "anything after the id")
        if data[0] == 6:
            expect(any(data[1:19]), True, "an id")
        if data[0] != kind:
            return None
        m = bytearray(size)
        m[0] = reply
        m[1:19] = data[1:19]
        m[19:37] = pad("00:09:18:00:00:20", 18)
        m[37:53] = pad(ip, 16)
        m[53:69] = pad("255.255.0.0", 16)
        m[109:119] = pad(model[:9], 10)
        m[120:122] = struct.pack("<H", 80)
        if new:
            m[293:325] = pad(model, 32)
            m[333] = 1  # no password yet
        return bytes(m)

    return answer


def tplink(model, kind, mac):
    def answer(data):
        version, type_, op, size, flags, zero, _, crc = struct.unpack(">BBHHBBII", data[:16])
        expect((version, type_, op, flags, zero), (2, 0, 1, 17, 0), "header")
        expect(size, len(data) - 16, "length")
        expect(crc, zlib.crc32(data[:12] + bytes.fromhex("5a6b7c8d") + data[16:]), "CRC")
        key = json.loads(data[16:])["params"]["rsa_key"].strip().split("\n")
        expect((key[0], key[-1]), ("-----BEGIN PUBLIC KEY-----", "-----END PUBLIC KEY-----"), "key")
        expect(len(base64.b64decode("".join(key[1:-1]), validate=True)), 294, "size of a 2048-bit key")
        result = {"device_type": kind, "device_model": model, "device_name": "x", "mac": mac}
        result |= {"factory_default": False, "firmware_version": "1.3.14", "encrypt_type": ["3"]}
        return data[:16] + json.dumps({"error_code": 0, "result": result}).encode()

    return answer


def kasa(data):
    def code(source, decode):
        key, out = 171, bytearray()
        for b in source:
            out.append(key ^ b)
            key = b if decode else out[-1]
        return bytes(out)

    expect(json.loads(code(data, True)), {"system": {"get_sysinfo": {}}}, "question")
    info = {"type": "IOT.IPCAMERA", "model": "EC60(US)", "alias": "Spot", "sw_ver": "2.3.22", "mac": "74:FE:CE:00:00:28"}
    return code(json.dumps({"system": {"get_sysinfo": {"err_code": 0, "system": info}}}).encode(), False)


def pppp(data):
    # Anything but this one question, such as an answer to our answer, would open a session.
    expect(data, bytes.fromhex("f1300000"), "question")
    return bytes.fromhex("f1410014") + pad("VSTC", 8) + struct.pack(">I", 123456) + pad("ABCDE", 8)


def labels(name):
    return b"".join(bytes([len(l)]) + l.encode() for l in name.split(".")) + b"\0"


def mdns(ip, service, instance, port, txt):
    """Answers as RFC 6762 6.7 wants for a question from another port: repeating it, to the asker."""

    def answer(data):
        expect(data[:4], bytes(4), "id and flags")
        n, *rest = struct.unpack(">4H", data[4:12])
        expect(rest, [0, 0, 0], "record counts")
        at, names = 12, []
        for _ in range(n):
            parts = []
            while size := data[at]:
                parts.append(data[at + 1 : at + 1 + size].decode())
                at += 1 + size
            expect(data[at + 1 : at + 5], bytes.fromhex("000c8001"), "PTR, IN, unicast answer")
            names.append(".".join(parts))
            at += 5
        expect(at, len(data), "end of the questions")
        if service not in names:
            return None
        head = struct.pack(">6H", 0, 0x8400, 1, 1, 0, 3)
        question = labels(service) + struct.pack(">HH", 12, 1)

        def record(name, kind, body):
            return name + struct.pack(">HHIH", kind, 1, 10, len(body)) + body

        # Names after the first point back to it, as real answers do.
        to_service = b"\xc0\x0c"
        full = bytes([len(instance)]) + instance.encode() + to_service
        first = record(to_service, 12, full)
        at = len(head) + len(question) + 2 + 10
        to_instance = struct.pack(">H", 0xC000 | at)
        host = labels("cam.local")
        return (
            head + question + first
            + record(to_instance, 33, struct.pack(">3H", 0, 0, port) + host)
            + record(to_instance, 16, b"".join(bytes([len(t)]) + t.encode() for t in txt) or b"\0")
            + record(host, 1, socket.inet_aton(ip))
        )

    return answer


def ssdp(ip, port, maker, model):
    xml = (
        '<?xml version="1.0"?><root xmlns="urn:schemas-upnp-org:device-1-0"><device>'
        f"<deviceType>urn:schemas-upnp-org:device:Basic:1</deviceType><friendlyName>x</friendlyName>"
        f"<manufacturer>{maker}</manufacturer><modelName>{model}</modelName><serialNumber>S26</serialNumber>"
        "</device></root>"
    )
    web(ip, port, {"/d.xml": ("text/xml", xml.encode(), {})})

    def answer(data):
        lines = data.decode().split("\r\n")
        expect((lines[0], lines[-2:]), ("M-SEARCH * HTTP/1.1", ["", ""]), "first line and end")
        head = dict(l.split(": ", 1) for l in lines[1:-2])
        expect((head["HOST"], head["MAN"]), ("239.255.255.250:1900", '"ssdp:discover"'), "HOST and MAN")
        expect(1 <= int(head["MX"]) <= 5 and head["ST"] in ("ssdp:all", "upnp:rootdevice"), True, "MX and ST")
        return (
            "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=1800\r\nEXT:\r\n"
            f"LOCATION: http://{ip}:{port}/d.xml\r\nSERVER: Linux UPnP/1.0\r\nST: {head['ST']}\r\nUSN: uuid:{ip}\r\n\r\n"
        ).encode()

    udp(ip, 1900, answer, asked="239.255.255.250")


udp("10.50.1.11", 37020, sadp("DS-2CD2042WD-I", "false"), asked="239.255.255.250")
udp("10.50.1.12", 37810, dhip, asked="direct")
kind, body, _ = html("ESP32 OV2640")
status = "application/json", b'{"xclk":20,"pixformat":4,"framesize":8,"quality":10}', {}
web("10.50.1.13", 80, {"/": (kind, gzip.compress(body), {"Content-Encoding": "gzip"}), "/status": status})
web("10.50.1.13", 81, {"/stream": FRAMES})
web("10.50.1.14", 8081, {"/": FRAMES})
web("10.50.1.15", 80, {"/": html("Printer")})
udp("10.50.1.16", 37020, sadp("DS-2CD2143G0-I", "true"))
udp("10.50.1.17", 5050, dahua)
udp("10.50.1.18", 2000, reolink("10.50.1.18", "Garage", "95270000YGAKNWKJ"), reply_port=3000)
udp("10.50.1.19", 34569, xmeye, reply_port=34569)
udp("10.50.1.20", 7701, hanwha(False, "10.50.1.20", "SNV-6084"), reply_port=7711)
udp("10.50.1.21", 7701, hanwha(True, "10.50.1.21", "XNV-6080RSA"), reply_port=7711)
udp("10.50.1.22", 20002, tplink("C100", "SMART.IPCAMERA", "F0-A7-31-00-00-22"))
udp("10.50.1.23", 20002, tplink("P100", "SMART.TAPOPLUG", "F0-A7-31-00-00-23"))
MDNS = "224.0.0.251"
udp("10.50.1.24", 5353, mdns("10.50.1.24", "_hap._tcp.local", "Hall", 51826, ["md=Cam X", "ci=17", "sf=0"]), asked=MDNS)
udp("10.50.1.25", 5353, mdns("10.50.1.25", "_rtsp._tcp.local", "Yard", 7555, []), asked=MDNS)
rtsp("10.50.1.25", 7555)
ssdp("10.50.1.26", 49152, "AXIS", "P3245-LV")
ssdp("10.50.1.27", 8200, "Justin Maggard", "Windows Media Connect compatible (MiniDLNA)")
udp("10.50.1.28", 9999, kasa)
udp("10.50.1.29", 32108, pppp)
web("10.50.17.16", 8080, {"/": html("Demo"), "/?action=stream": FRAMES}, server="MJPG-Streamer/0.2")
udp("10.51.0.18", 2000, reolink("10.51.0.18", "Shed", "95270000SECOND"), reply_port=3000)
udp("192.168.1.64", 37020, sadp("DS-2CD1021-I", "false"))
print("ready", flush=True)
