// Takes a USB device from the drivers of macOS and answers USB/IP requests for it. Only a program with
// administrator rights can do that, so this one is small and has no network access. `helper.rs`
// describes how it talks to the client.
#import <Foundation/Foundation.h>
#import <IOKit/IOKitLib.h>
#import <IOKit/IOMessage.h>
#import <IOKit/usb/IOUSBHostFamilyDefinitions.h>
#import <IOUSBHost/IOUSBHost.h>
#include <stdatomic.h>
#include <sys/socket.h>
#include <sys/un.h>

enum { SUBMIT = 1, UNLINK = 2, SUBMITTED = 3, UNLINKED = 4, HEADER = 48 };
enum { APPLE = 0x05ac, FIRST_PHONE = 0x1290, LAST_PHONE = 0x12af };
enum { MAX_TRANSFER = 16 << 20, READ_LENGTH = 65536 };
// The other computer must not use all memory of this one.
enum { MAX_WAITING = 1024, MAX_WAITING_BYTES = 256 << 20 };
// The error numbers of Linux, which USB/IP uses.
enum { NO_ENDPOINT = -2, STALLED = -32, PROTOCOL = -71, CANCELLED = -104, GONE = -108 };

static BOOL debug;
#define LOG(...) do { if (debug) NSLog(__VA_ARGS__); } while (0)

static void tell(NSString *text) { fprintf(stderr, "%s\n", text.UTF8String); }

static int statusOf(IOReturn code) {
  switch ((uint32_t)code) {
    case (uint32_t)kIOReturnSuccess: return 0;
    case (uint32_t)kUSBHostReturnPipeStalled: return STALLED;
    case (uint32_t)kIOReturnAborted: return CANCELLED;
    case (uint32_t)kIOReturnNoDevice:
    case (uint32_t)kIOReturnNotAttached:
    case (uint32_t)kIOReturnNotResponding: return GONE;
    default: return PROTOCOL;
  }
}

@interface Request : NSObject
@property uint32_t sequence;
@property NSUInteger length;
/// The request that cancels this one, or 0.
@property uint32_t unlink;
@end
@implementation Request
@end

/// One endpoint. A read of the device can outlive the request that started it, so reads and requests
/// are separate, and data without a request waits for the next one.
@interface Endpoint : NSObject
@property IOUSBHostPipe *pipe;
@property uint8_t address, interfaceNumber;
@property NSMutableArray<Request *> *waiting;
@property NSMutableArray<NSData *> *early;
@property NSUInteger reads;
@property BOOL closed;
@end
@implementation Endpoint
@end

/// The device, from the capture until it disappears. All methods run on its queue.
@interface Loan : NSObject
@property dispatch_queue_t queue;
@property IOUSBHostDevice *device;
@property NSMutableArray<IOUSBHostInterface *> *interfaces;
@property NSMutableDictionary<NSNumber *, Endpoint *> *endpoints;
/// The connection to the client, or -1. The system uses its number again, so `session` counts them.
@property int socket;
@property NSUInteger session, controls;
@property NSMutableData *received;
@property dispatch_semaphore_t ended;
@property (atomic) BOOL gone;
@end

@implementation Loan

/// Waits while the client is slow, so the device is not faster than the connection.
- (void)send:(NSData *)data {
  const uint8_t *bytes = data.bytes;
  for (size_t at = 0; at < data.length && self.socket >= 0;) {
    ssize_t sent = write(self.socket, bytes + at, data.length - at);
    if (sent <= 0) { dispatch_semaphore_signal(self.ended); return; }
    at += sent;
  }
}

- (void)answer:(uint32_t)sequence status:(int)status length:(NSUInteger)length data:(NSData *)data {
  uint32_t header[HEADER / 4] = {htonl(SUBMITTED), htonl(sequence), 0, 0, 0, htonl(status), htonl(length)};
  NSMutableData *message = [NSMutableData dataWithBytes:header length:HEADER];
  if (data) [message appendData:data];
  [self send:message];
}

/// Gives the data that arrived to the requests that wait.
- (void)deliver:(Endpoint *)endpoint {
  while (endpoint.early.count && endpoint.waiting.count) {
    NSData *data = endpoint.early[0];
    Request *request = endpoint.waiting[0];
    [endpoint.early removeObjectAtIndex:0];
    [endpoint.waiting removeObjectAtIndex:0];
    if (data.length > request.length) {
      NSRange rest = NSMakeRange(request.length, data.length - request.length);
      [endpoint.early insertObject:[data subdataWithRange:rest] atIndex:0];
      data = [data subdataWithRange:NSMakeRange(0, request.length)];
    }
    [self answer:request.sequence status:0 length:data.length data:data];
  }
}

- (void)failFirst:(Endpoint *)endpoint code:(IOReturn)code {
  LOG(@"endpoint %02x: %08x", endpoint.address, code);
  Request *request = endpoint.waiting.firstObject;
  if (!request) return;
  [endpoint.waiting removeObjectAtIndex:0];
  [self answer:request.sequence status:statusOf(code) length:0 data:nil];
}

- (void)read:(Endpoint *)endpoint length:(NSUInteger)length {
  NSMutableData *data = [NSMutableData dataWithLength:length];
  NSError *error = nil;
  endpoint.reads++;
  BOOL started = [endpoint.pipe enqueueIORequestWithData:data completionTimeout:0 error:&error completionHandler:^(IOReturn code, NSUInteger count) {
    endpoint.reads--;
    if (endpoint.closed) return;
    // A cancelled read can still have data, which the next request must get.
    if (code == kIOReturnSuccess || (code == kIOReturnAborted && count > 0)) {
      [endpoint.early addObject:[data subdataWithRange:NSMakeRange(0, count)]];
      [self deliver:endpoint];
    } else if (code != kIOReturnAborted) {
      [self failFirst:endpoint code:code];
    } else if (!self.gone && endpoint.reads < endpoint.waiting.count) {
      // A new request came before the end of the cancelled read.
      [self read:endpoint length:endpoint.waiting[endpoint.reads].length];
    }
  }];
  if (!started) {
    endpoint.reads--;
    [self failFirst:endpoint code:(IOReturn)error.code];
  }
}

- (void)closeEndpointsOf:(IOUSBHostInterface *)interface {
  uint8_t number = interface.interfaceDescriptor->bInterfaceNumber;
  for (NSNumber *key in self.endpoints.allKeys) {
    Endpoint *endpoint = self.endpoints[key];
    if (endpoint.interfaceNumber != number) continue;
    endpoint.closed = YES;
    for (Request *request in endpoint.waiting) {
      if (request.unlink) [self answerUnlink:request.unlink status:CANCELLED];
      else [self answer:request.sequence status:CANCELLED length:0 data:nil];
    }
    [endpoint.waiting removeAllObjects];
    [self.endpoints removeObjectForKey:key];
  }
}

- (void)openEndpointsOf:(IOUSBHostInterface *)interface {
  const IOUSBDescriptorHeader *at = NULL;
  while ((at = (const void *)IOUSBGetNextEndpointDescriptor(interface.configurationDescriptor, interface.interfaceDescriptor, at))) {
    Endpoint *endpoint = [Endpoint new];
    endpoint.address = ((const IOUSBEndpointDescriptor *)at)->bEndpointAddress;
    endpoint.interfaceNumber = interface.interfaceDescriptor->bInterfaceNumber;
    endpoint.waiting = [NSMutableArray new];
    endpoint.early = [NSMutableArray new];
    endpoint.pipe = [interface copyPipeWithAddress:endpoint.address error:nil];
    if (endpoint.pipe) self.endpoints[@(endpoint.address)] = endpoint;
  }
}

- (NSArray<NSNumber *> *)interfaceServices {
  NSMutableArray *services = [NSMutableArray new];
  io_iterator_t children;
  if (IORegistryEntryGetChildIterator(self.device.ioService, kIOServicePlane, &children)) return services;
  for (io_service_t child; (child = IOIteratorNext(children));) {
    if (IOObjectConformsTo(child, "IOUSBHostInterface")) [services addObject:@(child)];
    else IOObjectRelease(child);
  }
  IOObjectRelease(children);
  return services;
}

- (void)closeInterfaces {
  for (IOUSBHostInterface *interface in self.interfaces) {
    [self closeEndpointsOf:interface];
    [interface destroy];
  }
  [self.interfaces removeAllObjects];
}

/// Selects a configuration without the drivers of macOS, and takes all its interfaces.
- (int)configure:(uint16_t)value {
  NSError *error = nil;
  [self closeInterfaces];
  if (![self.device configureWithValue:value matchInterfaces:NO error:&error]) return statusOf((IOReturn)error.code);
  if (value == 0) return 0;
  NSUInteger expected = self.device.configurationDescriptor->bNumInterfaces;
  NSArray<NSNumber *> *services = @[];
  for (int turn = 0; turn < 100 && services.count < expected; turn++) {
    for (NSNumber *service in services) IOObjectRelease(service.unsignedIntValue);
    if (turn) usleep(10000);
    services = [self interfaceServices];
  }
  for (NSNumber *service in services) {
    IOUSBHostInterface *interface = nil;
    // Another program can look at a new interface for a moment.
    for (int turn = 0; turn < 100 && !interface; turn++) {
      if (turn) usleep(10000);
      interface = [[IOUSBHostInterface alloc] initWithIOService:service.unsignedIntValue options:0 queue:self.queue error:&error interestHandler:nil];
    }
    IOObjectRelease(service.unsignedIntValue);
    if (!interface) { LOG(@"interface: %@", error); continue; }
    [self.interfaces addObject:interface];
    [self openEndpointsOf:interface];
  }
  LOG(@"configuration %d: %lu of %lu interfaces", value, self.interfaces.count, expected);
  return 0;
}

- (int)select:(uint16_t)alternate of:(uint16_t)number {
  for (IOUSBHostInterface *interface in self.interfaces) {
    if (interface.interfaceDescriptor->bInterfaceNumber != number) continue;
    NSError *error = nil;
    [self closeEndpointsOf:interface];
    BOOL selected = [interface selectAlternateSetting:alternate error:&error];
    [self openEndpointsOf:interface];
    return selected ? 0 : statusOf((IOReturn)error.code);
  }
  return STALLED;
}

- (void)control:(uint32_t)sequence setup:(const uint8_t *)setup data:(NSMutableData *)output {
  IOUSBDeviceRequest request = {
    .bmRequestType = setup[0], .bRequest = setup[1], .wValue = OSReadLittleInt16(setup, 2),
    .wIndex = OSReadLittleInt16(setup, 4), .wLength = OSReadLittleInt16(setup, 6),
  };
  // macOS must know about these requests, so it has a method for each.
  if (request.bmRequestType == 0 && request.bRequest == kIOUSBDeviceRequestSetConfiguration) {
    return [self answer:sequence status:[self configure:request.wValue] length:0 data:nil];
  }
  if (request.bmRequestType == 1 && request.bRequest == kIOUSBDeviceRequestSetInterface) {
    return [self answer:sequence status:[self select:request.wValue of:request.wIndex] length:0 data:nil];
  }
  if (request.bmRequestType == 2 && request.bRequest == kIOUSBDeviceRequestClearFeature && request.wValue == 0) {
    BOOL cleared = [self.endpoints[@(request.wIndex & 0xff)].pipe clearStallWithError:nil];
    return [self answer:sequence status:cleared ? 0 : STALLED length:0 data:nil];
  }
  BOOL isInput = request.bmRequestType & 0x80;
  NSMutableData *data = isInput ? [NSMutableData dataWithLength:request.wLength] : output;
  NSUInteger session = self.session;
  NSError *error = nil;
  self.controls++;
  BOOL started = [self.device enqueueDeviceRequest:request data:data.length ? data : nil completionTimeout:5 error:&error completionHandler:^(IOReturn code, NSUInteger count) {
    LOG(@"control %02x %02x %04x %04x: %08x", request.bmRequestType, request.bRequest, request.wValue, request.wIndex, code);
    self.controls--;
    if (session != self.session) return;
    NSUInteger length = code ? 0 : count;
    [self answer:sequence status:statusOf(code) length:length data:isInput && length ? [data subdataWithRange:NSMakeRange(0, length)] : nil];
  }];
  if (started) return;
  self.controls--;
  [self answer:sequence status:statusOf((IOReturn)error.code) length:0 data:nil];
}

- (void)write:(Endpoint *)endpoint request:(Request *)request data:(NSMutableData *)data {
  NSError *error = nil;
  [endpoint.waiting addObject:request];
  BOOL started = [endpoint.pipe enqueueIORequestWithData:data.length ? data : nil completionTimeout:0 error:&error completionHandler:^(IOReturn code, NSUInteger count) {
    if (![endpoint.waiting containsObject:request]) return;
    [endpoint.waiting removeObject:request];
    if (request.unlink && code == kIOReturnAborted) return [self answerUnlink:request.unlink status:CANCELLED];
    [self answer:request.sequence status:statusOf(code) length:count data:nil];
    if (request.unlink) [self answerUnlink:request.unlink status:0];
  }];
  if (started) return;
  [endpoint.waiting removeObject:request];
  [self answer:request.sequence status:statusOf((IOReturn)error.code) length:0 data:nil];
}

- (void)submit:(uint32_t)sequence address:(uint8_t)address length:(NSUInteger)length setup:(const uint8_t *)setup data:(NSMutableData *)data {
  if ((address & 0x7f) == 0) return [self control:sequence setup:setup data:data];
  Endpoint *endpoint = self.endpoints[@(address)];
  if (!endpoint) return [self answer:sequence status:NO_ENDPOINT length:0 data:nil];
  Request *request = [Request new];
  request.sequence = sequence;
  request.length = length;
  if (!(address & 0x80)) return [self write:endpoint request:request data:data];
  [endpoint.waiting addObject:request];
  [self deliver:endpoint];
  if (endpoint.reads < endpoint.waiting.count) [self read:endpoint length:length];
}

- (void)answerUnlink:(uint32_t)sequence status:(int)status {
  uint32_t header[HEADER / 4] = {htonl(UNLINKED), htonl(sequence), 0, 0, 0, htonl(status)};
  [self send:[NSData dataWithBytes:header length:HEADER]];
}

/// macOS can only stop all transfers of an endpoint. Data that a stopped read has already waits for
/// the next read. A write has no such place, so it goes on while others wait behind it.
- (void)unlink:(uint32_t)target sequence:(uint32_t)sequence {
  for (Endpoint *endpoint in self.endpoints.allValues) {
    for (Request *request in endpoint.waiting.copy) {
      if (request.sequence != target) continue;
      BOOL isInput = endpoint.address & 0x80, isLast = YES;
      if (isInput) {
        [endpoint.waiting removeObject:request];
        isLast = endpoint.waiting.count == 0;
        [self answerUnlink:sequence status:CANCELLED];
      } else {
        request.unlink = sequence;
        for (Request *other in endpoint.waiting) isLast = isLast && other.unlink;
      }
      if (isLast) [endpoint.pipe abortWithOption:IOUSBHostAbortOptionSynchronous error:nil];
      return;
    }
  }
  [self answerUnlink:sequence status:0];
}

- (BOOL)hasRoomFor:(NSUInteger)length {
  NSUInteger count = self.controls;
  for (Endpoint *endpoint in self.endpoints.allValues) {
    count += endpoint.waiting.count;
    for (Request *request in endpoint.waiting) length += request.length;
  }
  return count < MAX_WAITING && length <= MAX_WAITING_BYTES;
}

/// Handles all complete requests. It returns false if the other computer breaks the protocol.
- (BOOL)handleReceived {
  NSUInteger at = 0;
  while (self.received.length - at >= HEADER) {
    uint8_t header[HEADER];
    [self.received getBytes:header range:NSMakeRange(at, HEADER)];
    uint32_t command = OSReadBigInt32(header, 0), sequence = OSReadBigInt32(header, 4);
    BOOL isInput = OSReadBigInt32(header, 12) != 0;
    uint32_t number = OSReadBigInt32(header, 16), length = OSReadBigInt32(header, 24);
    NSUInteger extra = command == SUBMIT && !isInput ? length : 0;
    if (command == SUBMIT ? length > MAX_TRANSFER || number > 15 : command != UNLINK) return NO;
    if (command == SUBMIT && ![self hasRoomFor:length]) return NO;
    if (self.received.length - at - HEADER < extra) break;
    NSMutableData *data = [[self.received subdataWithRange:NSMakeRange(at + HEADER, extra)] mutableCopy];
    at += HEADER + extra;
    if (command == UNLINK) [self unlink:OSReadBigInt32(header, 20) sequence:sequence];
    else [self submit:sequence address:number | (isInput ? 0x80 : 0) length:length setup:header + 40 data:data];
  }
  [self.received replaceBytesInRange:NSMakeRange(0, at) withBytes:NULL length:0];
  return YES;
}

/// Reads until the connection ends.
- (void)receiveFrom:(int)socket {
  for (;;) {
    NSMutableData *data = [NSMutableData dataWithLength:READ_LENGTH];
    ssize_t count = read(socket, data.mutableBytes, READ_LENGTH);
    if (count <= 0) break;
    data.length = count;
    __block BOOL valid = NO;
    dispatch_sync(self.queue, ^{
      [self.received appendData:data];
      valid = [self handleReceived];
    });
    if (!valid) break;
  }
  dispatch_semaphore_signal(self.ended);
}

/// Answers requests until the connection or the device ends.
- (void)serve:(int)socket description:(NSData *)description {
  dispatch_group_t reader = dispatch_group_create();
  dispatch_sync(self.queue, ^{
    self.received = [NSMutableData new];
    self.session++;
    self.socket = socket;
    [self send:description];
  });
  dispatch_group_async(reader, dispatch_get_global_queue(0, 0), ^{ [self receiveFrom:socket]; });
  dispatch_semaphore_wait(self.ended, DISPATCH_TIME_FOREVER);
  // This also ends a read or a write that waits.
  shutdown(socket, SHUT_RDWR);
  dispatch_group_wait(reader, DISPATCH_TIME_FOREVER);
  dispatch_sync(self.queue, ^{
    self.socket = -1;
    self.session++;
    [self closeInterfaces];
    self.ended = dispatch_semaphore_create(0);
  });
  close(socket);
}

@end

static Loan *current;

static id property(io_service_t service, NSString *name) {
  return (__bridge_transfer id)IORegistryEntryCreateCFProperty(service, (__bridge CFStringRef)name, NULL, 0);
}

static io_service_t findDevice(int vendor, int first, int last, NSString *serial) {
  io_iterator_t services;
  io_service_t found = 0;
  if (IOServiceGetMatchingServices(kIOMainPortDefault, IOServiceMatching("IOUSBHostDevice"), &services)) return 0;
  for (io_service_t service; (service = IOIteratorNext(services));) {
    int product = [property(service, @"idProduct") intValue];
    NSString *number = property(service, @"kUSBSerialNumberString");
    BOOL isVendor = [property(service, @"idVendor") intValue] == vendor;
    if (!found && isVendor && product >= first && product <= last && (!serial || [serial isEqual:number])) found = service;
    else IOObjectRelease(service);
  }
  IOObjectRelease(services);
  return found;
}

static Loan *capture(io_service_t service) {
  Loan *loan = [Loan new];
  __weak Loan *weak = loan;
  NSError *error = nil;
  loan.queue = dispatch_queue_create("device", DISPATCH_QUEUE_SERIAL);
  loan.interfaces = [NSMutableArray new];
  loan.endpoints = [NSMutableDictionary new];
  loan.socket = -1;
  loan.ended = dispatch_semaphore_create(0);
  loan.device = [[IOUSBHostDevice alloc] initWithIOService:service options:IOUSBHostObjectInitOptionsDeviceCapture queue:loan.queue error:&error interestHandler:^(IOUSBHostObject *object, uint32_t message, void *argument) {
    if (message != kIOMessageServiceIsTerminated) return;
    weak.gone = YES;
    dispatch_semaphore_signal(weak.ended);
  }];
  LOG(@"capture: %@", error);
  return loan.device ? loan : nil;
}

static NSData *describe(io_service_t service) {
  int speed = [property(service, @"USBSpeed") intValue];
  NSDictionary *description = @{
    @"name": property(service, @"kUSBProductString") ?: @"USB device",
    @"vendor": property(service, @"idVendor"),
    @"product": property(service, @"idProduct"),
    @"speed": speed >= 4 ? @"super" : speed == 3 ? @"high" : speed == 2 ? @"low" : @"full",
    // This program does not read the number in the requests.
    @"id": @(0x10001),
  };
  NSMutableData *line = [[NSJSONSerialization dataWithJSONObject:description options:0 error:nil] mutableCopy];
  [line appendBytes:"\n" length:1];
  return line;
}

/// Connects to the client. It returns -1 if the client has ended.
static int connectTo(const char *path) {
  struct sockaddr_un address = {.sun_family = AF_UNIX};
  if (strlcpy(address.sun_path, path, sizeof address.sun_path) >= sizeof address.sun_path) return -1;
  int connection = socket(AF_UNIX, SOCK_STREAM, 0);
  if (connect(connection, (struct sockaddr *)&address, sizeof address) == 0) return connection;
  close(connection);
  return -1;
}

int main(int count, char **arguments) {
  @autoreleasepool {
    debug = getenv("LEND_DEBUG") != NULL;
    if (count < 2) { tell(@"This program is a part of usb-tunnel. Do not start it."); return 2; }
    if (geteuid() != 0) { tell(@"This program needs administrator rights."); return 1; }
    unsigned vendor = APPLE, first = FIRST_PHONE, last = LAST_PHONE;
    if (count > 2) {
      if (sscanf(arguments[2], "%x:%x", &vendor, &first) != 2) { tell(@"Give the device as VENDOR:PRODUCT."); return 2; }
      last = first;
    }
    signal(SIGPIPE, SIG_IGN);
    __block atomic_bool stopping = false;
    NSMutableArray *sources = [NSMutableArray new];
    for (NSNumber *number in @[@(SIGINT), @(SIGTERM), @(SIGHUP)]) {
      signal(number.intValue, SIG_IGN);
      dispatch_source_t source = dispatch_source_create(DISPATCH_SOURCE_TYPE_SIGNAL, number.intValue, 0, dispatch_get_global_queue(0, 0));
      dispatch_source_set_event_handler(source, ^{
        stopping = true;
        @synchronized (sources) { if (current) dispatch_semaphore_signal(current.ended); }
      });
      dispatch_resume(source);
      [sources addObject:source];
    }
    NSActivityOptions options = NSActivityUserInitiated | NSActivityIdleSystemSleepDisabled;
    id<NSObject> awake = [NSProcessInfo.processInfo beginActivityWithOptions:options reason:@"A USB device is lent"];
    NSString *serial = nil;
    BOOL told = NO;
    while (!stopping) {
      @autoreleasepool {
        io_service_t service = findDevice(vendor, first, last, serial);
        if (!service) {
          if (access(arguments[1], F_OK) != 0) break;
          if (!told) tell(@"Connect the device to this Mac with a cable. Unlock it if it is a phone.");
          told = YES;
          usleep(50000);
          continue;
        }
        serial = property(service, @"kUSBSerialNumberString") ?: serial;
        NSData *description = describe(service);
        Loan *loan = capture(service);
        if (!loan) { usleep(200000); continue; }
        @synchronized (sources) { current = loan; }
        while (!stopping && !loan.gone) {
          int connection = connectTo(arguments[1]);
          if (connection < 0) { stopping = true; break; }
          [loan serve:connection description:description];
        }
        @synchronized (sources) { current = nil; }
        told = NO;
        [loan.device destroy];
        // Without a serial number, another device of the same type could take its place.
        if (loan.gone && !serial.length) break;
      }
    }
    [NSProcessInfo.processInfo endActivity:awake];
  }
  return 0;
}
