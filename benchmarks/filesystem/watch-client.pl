use strict;
use warnings;
use IO::Socket::INET;
use Socket qw(IPPROTO_TCP TCP_NODELAY);
use JSON::PP qw(encode_json);
use Time::HiRes qw(clock_gettime CLOCK_MONOTONIC);

my ($port, $work, @watch) = @ARGV;
my $sock = IO::Socket::INET->new(PeerAddr => '127.0.0.1', PeerPort => $port,
                                 Proto => 'tcp', Timeout => 10) or die "connect: $!";
setsockopt($sock, IPPROTO_TCP, TCP_NODELAY, pack('i', 1)) or die "setsockopt: $!";
sub reply {
    my ($fh) = @_;
    local $SIG{ALRM} = sub { die "watcher timed out\n" };
    alarm 15;
    my $line = <$fh> // die "watcher disconnected\n";
    alarm 0;
    chomp $line;
    return $line;
}
sub now_ms { return clock_gettime(CLOCK_MONOTONIC) * 1000; }
my %results;
for my $i (0..11) {
    my $start = now_ms();
    print {$sock} "ping\n" or die $!;
    reply($sock) eq 'PONG' or die "expected PONG\n";
    push @{$results{ping_ms}}, now_ms() - $start;
    for my $mode (qw(create edit exec_create)) {
        my $file = "$mode-$i";
        my $reader;
        if ($mode eq 'exec_create') {
            open($reader, '-|', @watch, $file) or die "docker exec: $!";
        } else {
            print {$sock} "$file\n" or die $!;
            $reader = $sock;
        }
        reply($reader) eq 'READY' or die "expected READY\n";
        $start = now_ms();
        open(my $fh, '>', "$work/$file") or die $!;
        print {$fh} 'changed' or die $!;
        close($fh) or die $!;
        my $event = reply($reader);
        if ($mode eq 'exec_create') { close($reader) or die "docker exec failed: $?"; }
        my $elapsed = now_ms() - $start;
        $event =~ /^(EVENT|TIMEOUT)$/ or die "unexpected event: $event";
        push @{$results{"${mode}_ms"}}, $event eq 'EVENT' ? $elapsed : undef;
    }
}
print encode_json(\%results), "\n";
