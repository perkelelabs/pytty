import Foundation
import PyTTYCore

/// Gives the terminals of the Linux to the other devices of the user: each connection to the port
/// gets a serial port with a `tyttyy serve` of its own. When Linux does not run, the connection closes.
nonisolated enum TerminalServer {
    /// The port of `tyttyy listen` on the other machines (docs/cluster.md).
    static let port: UInt16 = 9092

    /// Runs on a thread of Go. The library has checked that the device belongs to the user.
    static let accept: @convention(c) (Int32, UnsafePointer<CChar>?, UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> Void = { fd, _, name, id in
        guard pytty_device_allowed(name, id), let terminal = VirtualMachine.shared.dialTerminal() else {
            close(fd)
            return
        }
        Thread.detachNewThread {
            let other = DispatchSemaphore(value: 0)
            Thread.detachNewThread {
                copy(from: fd, to: terminal)
                other.signal()
            }
            copy(from: terminal, to: fd)
            other.wait()
            close(fd)
            VirtualMachine.shared.hangUp(terminal)
        }
    }

    /// Until one side ends, which ends the copy in the other direction too.
    private static func copy(from source: Int32, to target: Int32) {
        let size = 65536
        let buffer = UnsafeMutableRawPointer.allocate(byteCount: size, alignment: 16)
        defer { buffer.deallocate() }
        reading: while true {
            let count = read(source, buffer, size)
            if count < 0, errno == EINTR { continue }
            guard count > 0 else { break }
            var done = 0
            while done < count {
                let written = write(target, buffer + done, count - done)
                if written < 0, errno == EINTR { continue }
                guard written > 0 else { break reading }
                done += written
            }
        }
        shutdown(source, SHUT_RDWR)
        shutdown(target, SHUT_RDWR)
    }
}
